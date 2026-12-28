/**
 * Whether the agent and the driver are part of this program, as in the Windows app. The core marks the address of a
 * page there (`page_url` in app.rs). The browser preview and an app with the Python bridge have no mark.
 */
export const isNative = (params: URLSearchParams): boolean => params.get("native") === "1";
