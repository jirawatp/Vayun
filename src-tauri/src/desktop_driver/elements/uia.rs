//! UI Automation itself. Everything here lives and dies on the one thread
//! that `open` runs on, because any call can wait for another program.
use super::{
    reader::{name, Inside, Reader},
    tree::{cut, role, Action, Answer, Checked, Expansion, Facts, Fault, Host, Offers, Text, Tree},
};
use crate::desktop_driver::{
    directory::{
        system::{Hwnd, System},
        win32::{Com, Live as Directory},
    },
    rights,
    wire::{Code, Failure, Result},
};
use std::sync::Arc;
use windows::{
    core::{Error, Interface, BSTR},
    Win32::{
        Foundation::{HWND, RECT},
        System::{
            Com::{CoCreateInstance, CLSCTX_INPROC_SERVER, SAFEARRAY},
            Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayUnaccessData},
            Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_I4},
        },
        UI::Accessibility::*,
    },
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::IsWindowEnabled,
    WindowsAndMessaging::{
        GetClassNameW, GetWindowDisplayAffinity, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible, ES_PASSWORD,
        GWL_STYLE,
    },
};

/// How long one program may keep us waiting. An action that opens a dialog
/// can take this long as well: some programs answer when it is closed.
const CONNECT_MS: u32 = 500;
const ANSWER_MS: u32 = 1000;

const FACTS: [UIA_PROPERTY_ID; 24] = [
    UIA_ProcessIdPropertyId,
    UIA_NativeWindowHandlePropertyId,
    UIA_ControlTypePropertyId,
    UIA_NamePropertyId,
    UIA_AutomationIdPropertyId,
    UIA_FrameworkIdPropertyId,
    UIA_IsEnabledPropertyId,
    UIA_HasKeyboardFocusPropertyId,
    UIA_IsKeyboardFocusablePropertyId,
    UIA_IsPasswordPropertyId,
    UIA_IsOffscreenPropertyId,
    UIA_BoundingRectanglePropertyId,
    UIA_ToggleToggleStatePropertyId,
    UIA_SelectionItemIsSelectedPropertyId,
    UIA_ExpandCollapseExpandCollapseStatePropertyId,
    UIA_ValueIsReadOnlyPropertyId,
    UIA_IsInvokePatternAvailablePropertyId,
    UIA_IsTogglePatternAvailablePropertyId,
    UIA_IsSelectionItemPatternAvailablePropertyId,
    UIA_IsExpandCollapsePatternAvailablePropertyId,
    UIA_IsScrollItemPatternAvailablePropertyId,
    UIA_IsValuePatternAvailablePropertyId,
    UIA_IsTextPatternAvailablePropertyId,
    UIA_RuntimeIdPropertyId,
];

/// The text of an element is not in this list on purpose. It is asked for
/// alone, after the element said that it is not a password.
struct Live {
    automation: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    facts: IUIAutomationCacheRequest,
    // Last: everything above needs it.
    _com: Com,
}

fn fault(error: &Error) -> Fault {
    const TIMEOUT: u32 = 0x8007_05b4;
    match error.code().0 as u32 {
        UIA_E_ELEMENTNOTAVAILABLE => Fault::Gone,
        UIA_E_TIMEOUT | TIMEOUT => Fault::Slow,
        UIA_E_ELEMENTNOTENABLED | UIA_E_NOTSUPPORTED => Fault::Refused,
        _ => Fault::Failed,
    }
}

/// Success without an object is how UI Automation says "there is none".
fn optional<T>(result: windows::core::Result<T>) -> Answer<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        Err(error) if error.code().is_ok() => Ok(None),
        Err(error) => Err(fault(&error)),
    }
}

/// All facts of one element in one question.
fn request(automation: &IUIAutomation) -> windows::core::Result<IUIAutomationCacheRequest> {
    // SAFETY: a live object of this thread. The new one is empty.
    unsafe {
        let facts = automation.CreateCacheRequest()?;
        facts.SetTreeScope(TreeScope_Element)?;
        facts.SetAutomationElementMode(AutomationElementMode_Full)?;
        for property in FACTS {
            facts.AddProperty(property)?;
        }
        Ok(facts)
    }
}

/// On the thread that will use it.
pub(super) fn open() -> Result<Box<dyn Inside>> {
    const FAILED: Failure = Failure::new(Code::ObservationUnavailable, "UI Automation is not available");
    let com = Com::enter();
    // SAFETY: COM runs on this thread. Every object stays on it and goes
    // before `com` does.
    let made = unsafe {
        CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).and_then(|automation| {
            // Without this an action could move the focus to its element.
            automation.SetAutoSetFocus(false)?;
            automation.SetConnectionTimeout(CONNECT_MS)?;
            automation.SetTransactionTimeout(ANSWER_MS)?;
            Ok((
                automation.ControlViewWalker()?,
                request(&automation)?,
                automation.cast()?,
            ))
        })
    };
    let (walker, facts, automation) = made.map_err(|_| FAILED)?;
    let live = Live {
        automation,
        walker,
        facts,
        _com: com,
    };
    Ok(Box::new(Reader::new(live, Arc::new(Windows))))
}

struct Array(*mut SAFEARRAY);

impl Drop for Array {
    fn drop(&mut self) {
        // SAFETY: the owner of an array that Windows handed out.
        let _ = unsafe { SafeArrayDestroy(self.0) };
    }
}

impl Array {
    fn numbers(&self) -> Vec<i32> {
        let mut data = std::ptr::null_mut();
        // SAFETY: the array is valid until it is dropped. Its shape is
        // checked before its data is read, and the data is locked meanwhile.
        unsafe {
            let shape = &*self.0;
            let length = shape.rgsabound[0].cElements as usize;
            let numbers = shape.cDims == 1 && shape.cbElements == 4 && length <= 256;
            if !numbers || SafeArrayAccessData(self.0, &mut data).is_err() {
                return Vec::new();
            }
            let numbers = match data.is_null() {
                true => Vec::new(),
                false => std::slice::from_raw_parts(data.cast::<i32>(), length).to_vec(),
            };
            let _ = SafeArrayUnaccessData(self.0);
            numbers
        }
    }
}

fn identity(element: &IUIAutomationElement) -> Vec<i32> {
    // SAFETY: a live element. A new array belongs to us.
    match unsafe { element.GetRuntimeId() } {
        Ok(array) if !array.is_null() => Array(array).numbers(),
        _ => Vec::new(),
    }
}

/// `None` also when the program leaves the property out. The default that
/// Windows would put there says nothing about the element.
fn cached(element: &IUIAutomationElement, property: UIA_PROPERTY_ID) -> Option<VARIANT> {
    // SAFETY: a live element. The value frees itself.
    unsafe { element.GetCachedPropertyValueEx(property, true) }.ok()
}

fn flag(value: Option<VARIANT>) -> Option<bool> {
    let value = value.filter(|value| value.vt() == VT_BOOL)?;
    // SAFETY: the type says which field is valid.
    Some(unsafe { value.Anonymous.Anonymous.Anonymous.boolVal.0 } != 0)
}

fn number(value: Option<VARIANT>) -> Option<i32> {
    let value = value.filter(|value| value.vt() == VT_I4)?;
    // SAFETY: as above.
    Some(unsafe { value.Anonymous.Anonymous.Anonymous.lVal })
}

fn string(value: Option<VARIANT>) -> Option<String> {
    let value = value.filter(|value| value.vt() == VT_BSTR)?;
    // SAFETY: as above. The text is copied before the value frees it.
    Some(String::from_utf16_lossy(unsafe {
        &value.Anonymous.Anonymous.Anonymous.bstrVal
    }))
}

/// The old way to say it. Some programs forget the new one.
fn hides_typing(window: Hwnd) -> bool {
    let mut class = [0u16; 128];
    // SAFETY: a borrowed window number, and a buffer whose length is passed.
    let (length, style) = unsafe {
        (
            GetClassNameW(window.raw(), class.as_mut_ptr(), class.len() as i32),
            GetWindowLongW(window.raw(), GWL_STYLE),
        )
    };
    let class = class.get(..length.max(0) as usize).unwrap_or_default();
    let class = String::from_utf16_lossy(class).to_ascii_lowercase();
    class.contains("edit") && style & ES_PASSWORD != 0
}

fn facts(node: &IUIAutomationElement) -> Facts {
    let is = |property| flag(cached(node, property));
    let offers = |property| is(property) == Some(true);
    let words = |property| {
        string(cached(node, property))
            .map(|text| name(&text))
            .unwrap_or_default()
    };
    let window = number(cached(node, UIA_NativeWindowHandlePropertyId)).filter(|window| *window != 0);
    let window = window.map(|window| Hwnd(window as isize));
    let old_password = window.is_some_and(hides_typing);
    // SAFETY: a live element with this property in its cache.
    let rect = unsafe { node.CachedBoundingRectangle() }.ok().and_then(area);
    Facts {
        id: identity(node),
        pid: number(cached(node, UIA_ProcessIdPropertyId)).unwrap_or(0) as u32,
        window,
        role: role(number(cached(node, UIA_ControlTypePropertyId)).unwrap_or(0)),
        name: words(UIA_NamePropertyId),
        key: words(UIA_AutomationIdPropertyId),
        framework: words(UIA_FrameworkIdPropertyId),
        enabled: is(UIA_IsEnabledPropertyId),
        focused: is(UIA_HasKeyboardFocusPropertyId),
        focusable: is(UIA_IsKeyboardFocusablePropertyId),
        password: old_password.then_some(true).or_else(|| is(UIA_IsPasswordPropertyId)),
        offscreen: is(UIA_IsOffscreenPropertyId),
        rect,
        checked: number(cached(node, UIA_ToggleToggleStatePropertyId)).map(|state| match state {
            0 => Checked::Off,
            1 => Checked::On,
            _ => Checked::Mixed,
        }),
        selected: is(UIA_SelectionItemIsSelectedPropertyId),
        expansion: number(cached(node, UIA_ExpandCollapseExpandCollapseStatePropertyId)).map(|state| match state {
            0 => Expansion::Collapsed,
            1 => Expansion::Expanded,
            2 => Expansion::Partly,
            _ => Expansion::Leaf,
        }),
        read_only: is(UIA_ValueIsReadOnlyPropertyId),
        offers: Offers {
            invoke: offers(UIA_IsInvokePatternAvailablePropertyId),
            toggle: offers(UIA_IsTogglePatternAvailablePropertyId),
            select: offers(UIA_IsSelectionItemPatternAvailablePropertyId),
            expand: offers(UIA_IsExpandCollapsePatternAvailablePropertyId),
            scroll: offers(UIA_IsScrollItemPatternAvailablePropertyId),
            value: offers(UIA_IsValuePatternAvailablePropertyId),
            text: offers(UIA_IsTextPatternAvailablePropertyId),
        },
    }
}

impl Live {
    fn protection(&self, element: &IUIAutomationElement) -> Answer<Option<bool>> {
        // SAFETY: a live element. The value frees itself.
        let value = unsafe { element.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true) };
        value.map(|value| flag(Some(value))).map_err(|error| fault(&error))
    }

    fn pattern<T: Interface>(element: &IUIAutomationElement, pattern: UIA_PATTERN_ID) -> Answer<T> {
        // SAFETY: a live element, and the interface that belongs to the
        // pattern. Asking for it changes nothing, so a failure is a refusal.
        unsafe { element.GetCurrentPatternAs(pattern) }.map_err(|_| Fault::Refused)
    }
}

impl Tree for Live {
    type Node = IUIAutomationElement;

    fn root(&mut self, window: Hwnd) -> Answer<Self::Node> {
        // SAFETY: a borrowed window number. A wrong one is an error.
        unsafe {
            self.automation
                .ElementFromHandleBuildCache(HWND(window.raw().cast()), &self.facts)
        }
        .map_err(|error| fault(&error))
    }

    fn first_child(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>> {
        // SAFETY: live objects of this thread.
        optional(unsafe { self.walker.GetFirstChildElementBuildCache(node, &self.facts) })
    }

    fn next_sibling(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>> {
        // SAFETY: live objects of this thread.
        optional(unsafe { self.walker.GetNextSiblingElementBuildCache(node, &self.facts) })
    }

    fn parent(&mut self, node: &Self::Node) -> Answer<Option<Self::Node>> {
        // SAFETY: live objects of this thread.
        optional(unsafe { self.walker.GetParentElementBuildCache(node, &self.facts) })
    }

    fn refresh(&mut self, node: &Self::Node) -> Answer<Self::Node> {
        // SAFETY: live objects of this thread.
        unsafe { node.BuildUpdatedCache(&self.facts) }.map_err(|error| fault(&error))
    }

    fn facts(&self, node: &Self::Node) -> Facts {
        facts(node)
    }

    fn same(&mut self, one: &Self::Node, other: &Self::Node) -> Answer<bool> {
        // SAFETY: live objects of this thread.
        unsafe { self.automation.CompareElements(one, other) }
            .map(|same| same.as_bool())
            .map_err(|error| fault(&error))
    }

    fn text(&mut self, node: &Self::Node, limit: usize) -> Answer<Option<Text>> {
        let facts = self.facts(node);
        if facts.window.is_some_and(hides_typing) || self.protection(node)? != Some(false) {
            return Ok(None);
        }
        // SAFETY: live objects of this thread. The range is asked for a
        // bounded piece: twice the characters, as some take two units.
        let read = unsafe {
            if facts.offers.text && matches!(facts.role, "text_field" | "document") {
                let units = i32::try_from(2 * limit + 2).unwrap_or(i32::MAX);
                let pattern: IUIAutomationTextPattern = Self::pattern(node, UIA_TextPatternId)?;
                pattern.DocumentRange().and_then(|range| range.GetText(units)).map(Some)
            } else {
                let pattern: IUIAutomationValuePattern = Self::pattern(node, UIA_ValuePatternId)?;
                pattern.CurrentValue().map(Some)
            }
        };
        let read = match read {
            Err(error) if error.code().is_ok() => None,
            read => read.map_err(|error| fault(&error))?,
        };
        // It can have become a password while we asked. Then forget it.
        if self.protection(node)? != Some(false) {
            return Ok(None);
        }
        Ok(read.map(|text| cut(&String::from_utf16_lossy(&text), limit)))
    }

    fn act(&mut self, node: &Self::Node, action: Action, value: Option<&str>) -> Answer<()> {
        // SAFETY: live objects of this thread, and a text that outlives the call.
        unsafe {
            match action {
                Action::Invoke => Self::pattern::<IUIAutomationInvokePattern>(node, UIA_InvokePatternId)?.Invoke(),
                Action::Toggle => Self::pattern::<IUIAutomationTogglePattern>(node, UIA_TogglePatternId)?.Toggle(),
                Action::Select => {
                    Self::pattern::<IUIAutomationSelectionItemPattern>(node, UIA_SelectionItemPatternId)?.Select()
                }
                Action::Expand => {
                    Self::pattern::<IUIAutomationExpandCollapsePattern>(node, UIA_ExpandCollapsePatternId)?.Expand()
                }
                Action::Collapse => {
                    Self::pattern::<IUIAutomationExpandCollapsePattern>(node, UIA_ExpandCollapsePatternId)?.Collapse()
                }
                Action::ScrollIntoView => {
                    Self::pattern::<IUIAutomationScrollItemPattern>(node, UIA_ScrollItemPatternId)?.ScrollIntoView()
                }
                Action::Focus => node.SetFocus(),
                Action::SetValue => {
                    let pattern: IUIAutomationValuePattern = Self::pattern(node, UIA_ValuePatternId)?;
                    // The last look before the text goes out.
                    if self.protection(node) != Ok(Some(false)) {
                        return Err(Fault::Refused);
                    }
                    pattern.SetValue(&BSTR::from(value.ok_or(Fault::Refused)?))
                }
            }
        }
        .map_err(|error| fault(&error))
    }
}

fn area(rect: RECT) -> Option<[i32; 4]> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    (width > 0 && height > 0).then_some([rect.left, rect.top, width, height])
}

/// The window itself, without UI Automation.
struct Windows;

impl Host for Windows {
    fn protected(&self, window: Hwnd) -> Option<bool> {
        let mut affinity = 0;
        // SAFETY: one exclusive, valid buffer.
        let read = unsafe { GetWindowDisplayAffinity(window.raw(), &mut affinity) } != 0;
        read.then_some(affinity != 0)
    }

    fn usable(&self, window: Hwnd) -> bool {
        // SAFETY: plain values.
        let shown = unsafe {
            IsWindowVisible(window.raw()) != 0 && IsIconic(window.raw()) == 0 && IsWindowEnabled(window.raw()) != 0
        };
        // Wine, where the tests run, does not answer this. Windows does.
        let cloaked = Directory.cloaked(window).or(cfg!(test).then_some(false));
        shown && cloaked == Some(false)
    }

    fn permitted(&self, pid: u32) -> Option<bool> {
        rights::permitted(pid)
    }

    fn foreground(&self) -> Option<Hwnd> {
        Directory.foreground()
    }

    fn rect(&self, window: Hwnd) -> Option<[i32; 4]> {
        let mut rect = windows_sys::Win32::Foundation::RECT::default();
        // SAFETY: one exclusive, valid buffer.
        let read = unsafe { GetWindowRect(window.raw(), &mut rect) } != 0;
        let rect = RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        read.then_some(rect).and_then(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_driver::{
        directory::{self, events::Registry},
        elements::reader::Limits,
        request::{Cancel, Request, System as Clock},
        wire::token,
        TestWindow,
    };
    use serde_json::Value;
    use std::time::Duration;
    use windows::Win32::System::{Ole::SafeArrayCreateVector, Variant::VT_R4};

    /// Wine has no complete UI Automation, so there this only shows that the
    /// reader refuses to work without the settings that keep it harmless.
    #[test]
    fn a_real_window_is_listed_or_ui_automation_is_refused_as_a_whole() {
        let title = token("elements").unwrap();
        let program = TestWindow::open(&title);
        let _front = TestWindow::front();
        let registry = Arc::new(Registry::default());
        registry.set_active(true);
        let mut windows = directory::Windows::new("s".into(), Arc::new(Directory), registry);
        let request = Request::new(Arc::new(Clock), Cancel::default(), Duration::from_secs(20));
        let row = loop {
            // Other tests open and close windows meanwhile.
            match windows.catalogue(&program.app, &request) {
                Ok(rows) if rows["windows"][0]["window"].is_object() => break rows["windows"][0]["window"].clone(),
                _ => request.wait(Duration::from_millis(50)).unwrap(),
            }
        };
        let target = serde_json::json!({"session": "s", "instance": row["instance"], "rootWindow": row["window"],
            "surface": row["surface"], "node": null, "capture": null});
        let Ok(directory::binding::Target::Window(binding)) = directory::binding::Target::parse(&target, "s") else {
            panic!("a bound window");
        };
        let window = windows.resolve(&binding).unwrap();
        let limits = Limits {
            elements: 50,
            depth: 5,
            text: 100,
            offscreen: true,
        };
        match open() {
            Ok(mut inside) => {
                let list = inside.read(&window, &limits, &request).unwrap();
                assert_eq!(list["elements"][0]["name"], *title);
                assert_eq!(list["elements"][0]["parent"], Value::Null);
            }
            Err(failure) => assert_eq!(failure.code, Code::ObservationUnavailable),
        }
    }

    #[test]
    fn a_value_of_another_type_counts_as_missing() {
        assert_eq!(flag(Some(VARIANT::from(true))), Some(true));
        assert_eq!(flag(Some(VARIANT::from(1))), None);
        assert_eq!(number(Some(VARIANT::from(-7))), Some(-7));
        assert_eq!(number(Some(VARIANT::from(true))), None);
        assert_eq!(number(Some(VARIANT::default())), None);
        assert_eq!(string(Some(VARIANT::from("a\u{f6}"))).as_deref(), Some("a\u{f6}"));
        assert_eq!(string(Some(VARIANT::from(1))), None);
        let list = |kind, length, fill: &[i32]| {
            // SAFETY: a new array of four bytes each, filled within its length.
            unsafe {
                let array = Array(SafeArrayCreateVector(kind, 0, length));
                let mut data = std::ptr::null_mut();
                SafeArrayAccessData(array.0, &mut data).unwrap();
                std::ptr::copy_nonoverlapping(fill.as_ptr(), data.cast(), fill.len());
                SafeArrayUnaccessData(array.0).unwrap();
                array.numbers()
            }
        };
        assert_eq!(list(VT_I4, 3, &[42, -1, 7]), [42, -1, 7]);
        assert!(list(VT_R4, 300, &[]).is_empty(), "too long");
        assert!(list(VT_BOOL, 3, &[]).is_empty(), "not numbers");
    }

    #[test]
    fn an_error_says_whether_something_can_have_happened() {
        let fault = |code: u32| fault(&Error::from_hresult(windows::core::HRESULT(code as i32)));
        assert_eq!(fault(UIA_E_ELEMENTNOTAVAILABLE), Fault::Gone);
        assert_eq!((fault(UIA_E_TIMEOUT), fault(0x8007_05b4)), (Fault::Slow, Fault::Slow));
        assert_eq!(
            (fault(UIA_E_ELEMENTNOTENABLED), fault(UIA_E_NOTSUPPORTED)),
            (Fault::Refused, Fault::Refused)
        );
        // The program ended, or its code failed: the action can have worked.
        assert_eq!(
            (fault(0x8001_0108), fault(UIA_E_INVALIDOPERATION)),
            (Fault::Failed, Fault::Failed)
        );
        assert_eq!(optional::<()>(Err(Error::empty())), Ok(None));
    }
}
