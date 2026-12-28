# Vayun · คู่มือทำต่อหลังรอบ 17

ใช้กับ checkout ใหม่ได้โดยไม่ต้องเข้าถึงเครื่อง Windows เดิม ไฟล์ใน `build/` หรือ Git stash
เป้าหมายคือ **จบ Phase 2** ไม่มี Python และ C# ในแอปกับแพ็กเกจ Windows x64
macOS และ Linux ยังใช้ bridge Python ตามเดิม อย่าลบ `bridge/openskydive_bridge`

## ก่อนแก้

1. อ่าน [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md) และหัวข้อบนสุดของ
   [HANDOFF.md](HANDOFF.md) ตรวจ `git status --short --branch` กับ `git log -8 --oneline`
2. ใช้สาขางานของเซสชัน ห้ามแก้ `main` ห้าม force push ห้ามเปิด PR เว้นแต่ผู้ใช้สั่ง
3. บนเครื่อง Windows จำกัด CPU 10% และ RAM 2 GiB ด้วย [Job Object](native/guard/README.md)
   บนคลาวด์ผู้ใช้ยกเลิกเพดานแล้ว

## วิธีตรวจบนคลาวด์

ติดตั้ง `mingw-w64`, `wine` และ target `x86_64-pc-windows-gnu` แล้วรันตาม
[รอบ 17](qa/windows-runtime/migration-17.md#reproduction) เทียบรายชื่อเทสกับรอบก่อน เทสเดิมต้องไม่หาย
ผล Wine ไม่ใช่ผล Windows

## สิ่งที่ยังเรียก Python บน Windows

ตัวเลือกใน `src-tauri/src/app/handoff.rs` และ `app.rs` คืน `None` เมื่อไม่รองรับ
แล้ว `agent.rs` ใช้ `Worker::Process` ซึ่งเป็น Python ในบิลด์ปกติ และเป็นคำปฏิเสธใน `native-runtime`

| หมวด | งานที่เหลือ |
|---|---|
| MCP | ไม่มี ตรวจกับแพ็กเกจสุดท้าย |
| MCP Drive | งานเบื้องหลังเป็นค่าเริ่มต้น, ชุดค่า Private, ปุ่ม Esc/Alt/Win/F, รายชื่อแอป, การดึงแอปมาหน้า, ข้อผิดพลาดที่ไม่ควรจบงาน |
| MCP Handoff | โมเดลคลาวด์และภาพโดยไม่ต้องตั้งแฟล็ก |
| Agent บนแถบ | Guide/Dry/โน้ต/ภาพของโมเดลคลาวด์, ผู้ให้บริการ Custom, Private และงานเบื้องหลังเต็มรูป, เปิดแอป, ประวัติถามต่อ, แก้คำสั่งระหว่างรัน |
| เสียงและ Realtime | เสียงคุมงาน (พัก ต่อ หยุด แก้ ตอบ คิว ตัวเลข), เริ่มงานระหว่างพูด, Gemini Live เป็นผู้วางแผน |
| ตัวติดตั้ง | สลับบิลด์ปกติเป็น Rust ล้วน ถอด runtime และสคริปต์ Python |

Phase 2 คือเขียนตัวขับหน้าจอและ `ScreenStream.cs` ใหม่ใน Rust ไคลเอนต์ Rust ใช้คำสั่งของตัวขับเพียงส่วนน้อย
จึงย้ายเฉพาะ `hello`, `begin`, `finish`, `inspect`, `capture`, `execute` และ `cancel` ในรูปแบบที่ใช้จริง

## สิ่งที่ห้ามเปลี่ยน

- `gate.py`, `arbiter.py`, `hands_off.py`, `scope.py` และเทสของไฟล์เหล่านี้
- การถามก่อนส่งข้อมูลและก่อนส่งอินพุต ข้อความขออนุญาตต้องตรงกับสิ่งที่ส่งจริง
- คีย์ไม่อยู่ในบันทึก เหตุการณ์ ข้อผิดพลาด หรือเทส ปลายทางเครือข่ายใหม่ลงใน [privacy.md](docs/privacy.md)
- ไม่ใช้ API จริง คีย์ ไมค์ ลำโพง หน้าจอ หรืออินพุตจริงโดยไม่มีคำอนุญาตใหม่

## Benchmark

เมื่อถอด Python ครบ เทียบ `70aabdfa` กับรุ่นจบ Phase 1 บนเครื่องเดียวกัน แยก Cold Start กับ Warm Operation
แช่แข็งรุ่นนั้นเป็นฐานของ Phase 2 ก่อนถอด C# ต้องวัดบน Windows จริงเท่านั้น
