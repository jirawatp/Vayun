//! Only for the test of the whole path: the MCP server of this program, with a
//! real connection to the app and a test in place of the agent that uses it.
use super::*;
use std::{cell::RefCell, io::Read, net::TcpStream};

thread_local! {
    static SAVED: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

/// The settings file, which only the program's environment can move.
pub(super) fn saved() -> Option<Vec<u8>> {
    SAVED.with_borrow(Clone::clone)
}

pub(crate) struct Client {
    server: Server<Vec<u8>>,
    app: TcpStream,
    /// What of a line has come so far.
    part: Vec<u8>,
    calls: u64,
}

impl Client {
    pub(crate) fn connect(port: u16, token: &str, settings: &Value) -> Self {
        SAVED.set(Some(settings.to_string().into_bytes()));
        let app = TcpStream::connect(("127.0.0.1", port)).unwrap();
        app.set_nodelay(true).unwrap();
        app.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
        writeln!(&app, "{}", json!({ "token": token })).unwrap();
        let mut server = Server::new(mpsc::sync_channel(1).0, Vec::new(), scrub::Scrubber::fixture());
        server.scope = Scope {
            drive: true,
            handoff: true,
        };
        server.link = Some(transport::Link::over(app.try_clone().unwrap()));
        let mut client = Self {
            server,
            app,
            part: Vec::new(),
            calls: 0,
        };
        // The greeting is no message. Only an open connection has one.
        while client.line().is_none() {}
        client.write(&json!({"jsonrpc":"2.0","id":"hello","method":"initialize","params":{
            "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}));
        client.write(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        assert!(client.answers()[0]["result"].is_object());
        client
    }

    fn write(&mut self, message: &Value) {
        let bytes = format!("{message}\n");
        self.server.dispatch(Input::Client(bytes.as_bytes())).unwrap();
    }

    pub(crate) fn call(&mut self, tool: &str, arguments: &Value) {
        self.calls += 1;
        self.write(&json!({"jsonrpc":"2.0","id":self.calls,"method":"tools/call",
            "params":{"name":tool,"arguments":arguments}}));
    }

    fn line(&mut self) -> Option<Vec<u8>> {
        loop {
            if let Some(end) = self.part.iter().position(|byte| *byte == b'\n') {
                return Some(self.part.drain(..=end).collect());
            }
            let mut more = [0; 64 * 1024];
            match (&self.app).read(&mut more) {
                Ok(0) => panic!("the app closed the connection"),
                Ok(count) => self.part.extend(&more[..count]),
                Err(_) => return None,
            }
        }
    }

    /// Takes what the app sent, and gives what the calling agent gets.
    pub(crate) fn answers(&mut self) -> Vec<Value> {
        while let Some(line) = self.line() {
            self.server.dispatch(Input::App(1, &line)).unwrap();
        }
        self.server.expire_due().unwrap();
        let written = std::mem::take(&mut self.server.writer);
        let lines = written.split(|byte| *byte == b'\n').filter(|line| !line.is_empty());
        lines.map(|line| serde_json::from_slice(line).unwrap()).collect()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        SAVED.set(None);
    }
}
