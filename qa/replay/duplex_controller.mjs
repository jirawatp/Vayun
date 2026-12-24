// QA process only: run the real controller without opening a desktop window.
import { createServer } from "vite";
import { createInterface } from "node:readline";
const vite = await createServer({configFile:false, server:{middlewareMode:true, hmr:false}, appType:"custom"});
const { Controller } = await vite.ssrLoadModule("/src/ui/controller.ts");
const { parseEvent, serializeCommand } = await vite.ssrLoadModule("/src/core/protocol.ts");
let dispatch;
const controller = new Controller({
  transport: {
    onEvent(cb) { dispatch = cb; return () => {}; },
    send(command) { console.log(serializeCommand(command)); }
  }, clock: Date.now, newTaskId: () => "rows", render() {}, openPane() {}
});
controller.handle({type: "open"});
const provider = process.env.VAYUN_QA_QWEN_SCRIPT ? "qwen" : process.env.VAYUN_LIVE_BACKEND;
controller.handle({type: "toggleLiveVoice", provider});

createInterface({ input: process.stdin }).on("line", line => {
  const event = parseEvent(line);
  if (!event) return;
  dispatch(event);
}).on("close", () => { controller.dispose(); vite.close(); });
