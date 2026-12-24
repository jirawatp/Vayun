# Vayun (วายุน) · บันทึกส่งต่องาน 24 ธันวาคม 2026

ทำงานบน [vayun/preview](https://github.com/jirawatp/Vayun/tree/vayun/preview) เท่านั้น
เริ่มต่อจาก `627c3997` บนฐาน [openSkydive v0.3.0](https://github.com/ThinkFlowLab/openSkydive/tree/v0.3.0)
(`b4c3dcc4`) ภายใต้ Apache-2.0 เก็บ [LICENSE](LICENSE) และ [NOTICE](NOTICE) ไว้
ติดตั้งแอปเพื่อทดลองในเครื่องแล้ว ยังไม่มีการ merge เข้า main, เปิด PR หรือเผยแพร่ไฟล์ติดตั้ง

## แอปหายระหว่างการใช้ MCP Drive บน Windows

- ก่อนแก้ด้วย `5af1d62c` พบว่า `finish` สำเร็จ แต่ `begin` สองครั้งถัดไปรอประมาณ 5 วินาทีแล้วล้มเหลว
  จากนั้นไคลเอนต์เชื่อมต่อไม่ได้และไม่พบโปรเซส GUI ส่วน `task_status` ก่อนหน้านั้น
  อ่านสถานะในหน่วยความจำของไคลเอนต์ได้แม้หน้าต่างไม่ตอบ ไม่พบรายงาน Windows ที่ชี้สาเหตุของครั้งนั้นโดยตรง
- ทำให้โปรแกรมล้มซ้ำได้ในกรณีหนึ่งโดยไม่เปิด GUI ด้วย `--mcp --print-config extra`
  ทดสอบ `closed_diagnostics` บนสำเนา `main` ที่ `2f183d85` และบน preview ก่อนแก้
  เมื่อปิดด้านอ่านของ stderr โปรแกรม panic ออกด้วยรหัส 101 แทนรหัสแจ้งวิธีใช้ 2
  บนไฟล์ที่ติดตั้งก่อนแก้ ล้ม 10/10 ครั้งเมื่อปิดด้านอ่าน และออกตามปกติ 10/10 ครั้งเมื่อเปิดไว้
  ไฟล์ release ใหม่คืนรหัส 2 ครบ 10/10 ทั้งสองกรณี ไม่มีข้อความปะปนใน stdout
  เส้นทางที่ปฏิเสธงานล่าช้าและการรายงานปัญหาหน้าต่างใช้วิธีเขียนแบบเดียวกัน
  เปลี่ยนเป็นการเขียนที่ยอมรับข้อผิดพลาดได้ ไม่ส่งข้อความไป stdout ของ MCP ไม่เพิ่มไฟล์บันทึก
- ส่งคำขอผ่านเธรดหน้าต่างโดยปล่อยล็อกคิวก่อนเรียก WebView รอให้หน้าใหม่ลงทะเบียนเมื่อโหลดซ้ำ
  ปฏิเสธคำขอเมื่อหน้าต่างหายหรือส่งไม่สำเร็จ ตรวจสถานะงานและ Private ซ้ำก่อนส่ง
  คำขอหมดอายุหรือมาจากรอบก่อนปิด MCP ใช้เริ่มงานหรือเปลี่ยนการรับคลิกของงานใหม่ไม่ได้
  คงเส้นตาย 5 วินาทีและการตรวจรหัสครั้งสุดท้ายก่อนส่งเข้า bridge ไม่มีการเล่นอินพุตซ้ำ
  สองเทสต์จำลองการส่งล้มเหลวและหน้าโหลดใหม่เทียบกับพฤติกรรมเดิมบนสำเนา main ด้วยตัวจำลอง
  ที่ส่งทันทีและทิ้งผลการส่งเหมือนโค้ดเดิม ทั้งสองเคสล้มก่อนแก้และผ่านหลังแก้
- ตรวจไคลเอนต์ `vayun.exe --mcp --tools drive` กับ `FakeApp` ผ่าน loopback แยกจากแอปที่ใช้งาน
  ทั้งรุ่นก่อนแก้และรุ่นใหม่ทำ `begin` → 3 ขั้นจำลอง → `finish` ครบ 50 งานต่อรุ่น รวม 150 ขั้นต่อรุ่น
  หลังงานแรกจำลองให้แอปไม่ตอบ `begin` สองครั้งแล้วตัดการเชื่อมต่อ ไคลเอนต์ต่อกลับได้
  ไม่มีการส่งขั้นตอนซ้ำ รุ่นใหม่รอ 5.03 และ 5.01 วินาทีตามลำดับ การตรวจนี้ไม่ได้ครอบคลุม WebView จริง
- ใช้ชุด Windows เทียบเท่า `scripts/test.sh` ตามตารางด้านล่าง
  `npm run typecheck` ผ่าน, `npm run test -- --maxWorkers=3` ผ่าน 1,283 เคสใน 31 ไฟล์
  `cargo test --offline --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast` ผ่าน 452 ข้าม 4
  ระหว่างเก็บโปรเซสลูกที่จบไปแล้วมีข้อความจาก taskkill ว่าไม่พบโปรเซส เทสต์ผ่าน
  `cargo clippy --offline --locked --manifest-path src-tauri/Cargo.toml -- -D warnings` ผ่าน
  รัน `input_settings` กับ bridge จำลองและ `portable_demo` แยกด้วย `--ignored` ผ่านทั้งสองเคส
  `qa/check_windows_demo.py` ผ่านทั้งปฏิเสธและอนุมัติ 2 และ 4 ขั้นตามลำดับ
  `& $py -m unittest discover -s scripts/tests` ผ่าน 153 ข้าม 36
  `& $py -m pytest -q --disable-warnings -m "not live" --tb=short --junitxml=build/crash-nonlive.xml bridge/tests`
  ผ่าน 5,587 ข้าม 204 ตัด live 3, xfailed 3, warnings 2,792 ใน 712.82 วินาที
  เคสที่คาดว่าจะล้มและกลุ่มที่ข้ามเหมือนรอบก่อน ไม่ได้ทดสอบระบบเสียงจริง, Qwen, โมเดล,
  เมาส์, คีย์บอร์ด, การจับหน้าจอจริง หรือการค้างของ WebView ในงานจริง
  ไม่ได้รันชุดเฉพาะ macOS/Linux, CI, ไดรเวอร์แยกหรือ rustfmt ทั้งโครงการซ้ำในรอบนี้
- สร้างด้วย `scripts/build-windows-app.ps1 -WithRuntime` ได้ 49 โมดูล ไม่พบพาธส่วนตัวในไฟล์โปรแกรม
  ใช้ `npm run tauri -- bundle --bundles nsis` กับ config ชุดเดียวกับรุ่นตรวจคำสั่ง Drive ด้านล่าง
  ได้ `src-tauri/target/release/bundle/nsis/Vayun_0.3.0_x64-setup.exe` 167,104,838 ไบต์
  SHA-256 `551f17741b1c9e969d4b74ef9984ffc811ab326147e2a1940157677bfbde6045`
  ตรวจในตัวติดตั้งแล้วตรงกับไฟล์ Python 110 ไฟล์และโปรแกรมที่ใส่ข้อมูล NSIS แล้ว
  SHA-256 ของโปรแกรมที่ติดตั้ง `9caf80cf4ed186be3834a3b5f0fa5c2ff8763ee9a0dea7d1521d282dd3eb407d`
  เก็บตัวติดตั้งรุ่นก่อนหน้าใน `build/Vayun_0.3.0_x64-before-crash-fix-setup.exe` เฉพาะเครื่องนี้
- แอปรุ่นเดิมถูกเปิดขึ้นอีกครั้งระหว่างบิลด์ ตรวจสถานะ MCP ว่าจบงานก่อนอัปเดต
  ติดตั้งด้วย `/S /UPDATE` คืนรหัส 0 ค่าแฮชของ settings และภาพ Lumi ไม่เปลี่ยน
  เปิด GUI ใหม่โดยแยกช่องรับส่งข้อความจากเชลล์ ยืนยันว่าเกิด endpoint ใหม่ที่ฟังเฉพาะ 127.0.0.1
  Codex app-server ใหม่รายงาน `connected` พบ Drive ทั้ง 6 เครื่องมือและ `task_status` ตอบ `idle`
  ไคลเอนต์เดิมเรียกสถานะได้อีกครั้ง ค่าที่ตอบอาจยังเป็นงานล่าสุดของไคลเอนต์นั้น
  ไฟล์ที่ติดตั้งจริงผ่านเทสต์ช่อง stderr เปิดและปิดอย่างละ 10 ครั้งและ `input_settings` ผ่าน bridge จำลอง
  สี่ไฟล์ pytest ของ MCP Drive ที่ระบุในหัวข้อถัดไปโหลดจาก bridge ที่ติดตั้งแล้ว ผ่าน 168 เคส มี 2 warnings
  ไม่มีการสั่งงาน MCP ควบคุมเดสก์ท็อปจริงเพื่อทดสอบ ไม่มีการเซ็นหรือเผยแพร่ตัวติดตั้ง

## ป้องกันคำสั่งเมาส์และคีย์บอร์ดซ้ำใน MCP Drive

- `cbc4d116` ตรวจคำสั่ง SDK จากโครงสร้าง Python ก่อนส่งไปไดรเวอร์ แยกการคลิกกับพิมพ์คนละขั้น
  ตรวจจอใหม่หลังการเลื่อนก่อนคลิก และตรวจโฟกัสก่อนส่งแป้นพิมพ์ไปยังช่องปัจจุบัน
  การพิมพ์ที่ระบุองค์ประกอบโดยตรงมีเป้าหมายของตัวเอง คำสั่งที่เข้าระหว่างพักด้วยมือจะไม่ถูกเล่นซ้ำ
  หากผลของขั้นก่อนหน้าไม่ชัด ให้เรียก `observe` ที่แอปเดิม
- `act` รับ `request_id` เพิ่มได้ การใช้รหัสเดิมซ้ำในงานเดียวบน MCP server เดิมคืน `not_run`
  รองรับ 4,096 รหัสต่อการเริ่มงานสำเร็จ ไม่เก็บภาพหรือข้อความผลลัพธ์ซ้ำเพื่อใช้ตอบครั้งถัดไป
  ถ้าไม่ส่งรหัส การตรวจคำสั่งซ้ำยังทำงานตาม [คู่มือ Drive](docs/mcp.md#moving-clicking-and-typing-with-drive)
  แต่ไม่ครอบคลุม Python ทุกแบบ ให้เชื่อมต่อ MCP ใหม่หากไคลเอนต์เดิมยังใช้ schema เก่า
- เมื่อผลอ่านมีข้อความขอยืนยันว่าเป็นมนุษย์หรือจำกัดคำขอที่รู้จักในภาษาไทยและอังกฤษ
  ให้ผู้ใช้จัดการเองแล้วกด Resume หากมี `Retry-After` เป็นวินาทีจะกันการกลับก่อนเวลา
  ไม่มีการกลับไปทำงานเองเมื่อครบกำหนด ตรวจซ้ำด้วยผลเต็มของขอบเขตเดิมก่อนส่งอินพุตใหม่
  ไม่เปิด OCR ไม่ดักคำขอเครือข่าย ไม่แก้ CAPTCHA ไม่ใช้ช่องทางอื่นเพื่อผ่านข้อจำกัด
  เอกสารแนะนำให้ผู้เรียกเลือก API ที่เจ้าของบริการอนุญาต งานที่จำกัดให้ใช้หน้าจอยังต้องใช้หน้าจอ
  ไม่มีการเชื่อมต่อบริการใหม่ ดู [Privacy](docs/privacy.md) สำหรับข้อมูลที่ไคลเอนต์ได้รับ
- ทำซ้ำปัญหาด้วยเทสต์ใหม่ 5 เคสบน main และ preview ก่อนแก้ ตรวจด้วย
  `& $py -I -B qa/bench_drive_inputs.py` เทียบ `--bridge` ที่แตกจาก `1cb79d27` อย่างละ 50 งาน
  การคลิกหลังเลื่อนโดยไม่ตรวจจอ คลิกซ้ำ และพิมพ์ซ้ำจาก 50 ครั้งเหลือ 0 ครั้งต่อกรณี
  คำสั่งที่ตั้งใจยังทำได้ครบ มัธยฐาน 1.935 และ 2.267 มิลลิวินาทีตามลำดับ
  [ตัวเลขนี้](docs/performance.md#drive-input-checks) ใช้เดสก์ท็อปจำลอง ไม่ใช่อัตราตรวจจับบอตของเว็บไซต์
- ชุด Windows เทียบเท่า `scripts/test.sh` ตามตารางด้านล่าง ผ่าน `npm run typecheck`
  Vitest 1,283 เคสใน 31 ไฟล์, Rust 449 เคส ข้าม 4, Clippy ผ่าน
  ทดสอบ `input_settings` และ `portable_demo` ที่ข้ามแยกด้วย `--ignored` ผ่านทั้งคู่
  `qa/check_windows_demo.py` ผ่าน 2 และ 4 ขั้นตามการปฏิเสธหรืออนุมัติ
  `& $py -m unittest discover -s scripts/tests` ผ่าน 153 ข้าม 36 จาก 189 เคส
  pytest เฉพาะส่วนที่เกี่ยวข้องผ่าน 1,131 เคส มี 2 xfailed และ 6 warnings
  เทสต์แยกจังหวะพักกับหมดเวลาใน `test_code_loop.py` เคยล้มหนึ่งครั้งเมื่อรันหลายชุดพร้อมกัน
  รันซ้ำแบบแยกผ่าน 12/12 โดยไม่แก้เทสต์นั้น
  ตรวจผ่าน `FakeApp` บน loopback เชื่อมกับ Session และเดสก์ท็อปจำลองในงานเดียว
  ไม่ทดสอบกับเว็บไซต์จริง ไม่ส่งเมาส์หรือแป้นพิมพ์จริง และไม่เรียกโมเดลหรือไมโครโฟน
- `& $py -m pytest -q --disable-warnings -m "not live" --tb=short --junitxml=build/drive-final-nonlive.xml bridge/tests`
  ผ่าน 5,586 ข้าม 204 ตัด live 3, xfailed 3, warnings 2,792 ใน 424.60 วินาที
  กรณีที่ยังเป็น xfailed คือปุ่ม canvas ไม่มีป้าย 2 เคสและการคืนลายเซ็นของ OpenJiuwen 1 เคสตามรายละเอียดด้านล่าง
  เพิ่มเทสต์เชื่อมต่อ MCP ผ่านซ็อกเก็ตจำลองหลัง pytest เก็บรายชื่อชุดเต็มแล้ว จึงรันแยกและรวมไว้ในชุด 1,131 เคส
  ตรวจซ้ำด้วย `pytest` ที่โหลดโมดูลจากโฟลเดอร์ release โดยตรง
  ไฟล์ `test_drive_input.py`, `test_drive_notice.py`, `test_drive_safeguards.py`, `test_mcp_server.py`
  ผ่าน 168 เคส มี 2 warnings ไม่บวกซ้ำกับชุดเต็ม ไม่ได้รันชุดเฉพาะ Unix และ macOS ในรอบ Windows นี้

## เปลี่ยนการยืนยันและการหยุดชั่วคราวระหว่างงาน

- `5cf161f8` ส่งค่าที่บันทึกจากหน้าตั้งค่าไปยังงานเดิมทั้งในแอปและ MCP Drive
  สวิตช์ถามทุกครั้ง ถามก่อนขั้นตอนเสี่ยง และหยุดเมื่อใช้เมาส์หรือแป้นพิมพ์มีผลกับขั้นตอนถัดไป
  เดิมทั้งสามค่าถูกอ่านตอนเริ่ม bridge เท่านั้น การเปลี่ยนโมเดลยังรอให้งานจบ
- คำถามที่เปิดอยู่ยังรอคำตอบ งานที่พักไว้ยังรอ Resume การเปิดถามทุกครั้งยกเลิกสิทธิ์คลิกซ้ำ
  คงโหมดและขอบเขตงานเดิม รวมถึงข้อบังคับของ TaskPolicy และ Demo แบบพกพา
  Codex อาจถามก่อนเรียกเครื่องมือตามการตั้งค่าของตัวเอง ดู [คู่มือ](docs/using.md#how-sure-is-asks-first)
- ทำซ้ำปัญหาด้วยเทสต์ Drive ก่อนแก้บน main ที่แตกจาก Git และบน preview
  เทียบ `8ef8b359` กับรุ่นใหม่ด้วย `build/input-compare.py` ในเครื่องอย่างละ 50 รอบ
  จำลองหนึ่งงานต่อรอบ ปิดถามทุกครั้งแล้วคลิกทั่วไป 10 ครั้ง รุ่นเดิมถาม 10 ครั้ง รุ่นใหม่ 0 ครั้ง
  ทั้งสองรุ่นถามก่อนส่งข้อความและถามเมื่อเปิดถามทุกครั้งกลับ ปฏิเสธแล้วไม่มีการส่งทั้งสองขั้น
  มัธยฐานต่อคลิกทั่วไป 1.95 และ 1.53 มิลลิวินาทีตามลำดับ ใช้คำตอบจำลองทันที
  ผลนี้ไม่รวมเวลารอผู้ใช้ โมเดล หรือการทำงานของแอปจริง
- ผลบน Windows รอบนี้ใช้คำสั่งเทียบเท่า `scripts/test.sh` ตามตารางด้านล่าง
  `npm run typecheck` ผ่าน, Vitest 1,281 เคสใน 31 ไฟล์, Vite 49 โมดูล
  `cargo test` ผ่าน 449 ข้าม 4, Clippy ผ่าน สองเคสที่ข้ามต้องใช้อุปกรณ์เสียงหรือ Qwen จริง
  อีกสองเคสแยกรันด้วย `--test portable_demo -- --ignored` และ `--test input_settings -- --ignored`
  ผ่านทั้งคู่ ระบุ `VAYUN_TEST_BRIDGE` เป็นพาธเต็มของ `src-tauri/target/release/bridge`
  เพื่อทดสอบ Rust ส่งคำสั่งผ่านท่อจริงไปยัง Python ด้วย `--fake` ในงานเดียว
  `qa/check_windows_demo.py` ผ่านทั้งปฏิเสธและอนุมัติ ได้ 2 และ 4 ขั้นตามลำดับ
- pytest รอบแรกพบ 3 เคสที่ตัวเฝ้าดูการขยับเมาส์ไม่เริ่มทำงานกับอุปกรณ์เสียงจำลอง
  แก้ให้รอเฉพาะช่วงที่ยังไม่มีตัวตรวจจับ ชุดเฉพาะผ่าน 713 เคส รันใหม่ทั้งชุดด้วย
  `& $py -m pytest -q --disable-warnings -m "not live" --tb=short --junitxml=build/input-final-nonlive.xml bridge/tests`
  ผ่าน 5,434 ข้าม 204 ตัด live 3, xfailed 3, warnings 2,793 ใน 403 วินาที
  `& $py -m unittest discover -s scripts/tests` ผ่าน 153 ข้าม 36 จาก 189 เคส
  ยังไม่ได้ทดสอบกับเดสก์ท็อปจริงหรือโมเดลจริงตามขอบเขต และไม่ได้รันชุด Unix ในรอบ Windows นี้

## มาสคอตและ Codex Desktop

- `bba9ecc3` รองรับ [มาสคอตส่วนตัว](docs/using.md#personal-mascot) จาก `mascot-spritesheet.png`
  ข้างไฟล์ตั้งค่า เปิดแอปใหม่เมื่อเปลี่ยนภาพ ชุดติดตั้งใช้ Glide เมื่อไม่มีภาพส่วนตัวหรือเปิดภาพไม่ได้
  ภาพและหน้าพรีวิวเฉพาะเครื่องอยู่นอก Git ไอคอนแอปและไอคอนถาดระบบยังใช้โลโก้ Vayun
- 13 ท่าจากสถานะเดิมของแถบงานและทิศที่ลาก ท่ามองรอบตัวใช้ชื่อขั้นตอน Drive เป็นคำใบ้
  ใช้แถบอนุมัติเพื่อตรวจสอบคำขอจริงเสมอ ภาพเคลื่อนไหวไม่มีผลต่อการอนุมัติ
- เปิด MCP เป็นรายเครื่องผ่าน `vayun.exe --mcp --tools drive` ให้ Codex เลือกใช้
  `begin`, `observe`, `act`, `finish`, `task_status`, `stop` โดยมีการถามก่อน `observe` กับ `act`
  ขณะติดตั้งครั้งแรกเปิด Confirm All ในแอป ผู้ใช้ปรับได้ภายหลัง การติดตั้งใหม่ยังปิด MCP โดยปริยาย
  Drive ใช้โมเดลฝั่งผู้เรียก ไม่ต้องตั้ง API key ใน Vayun โปรไฟล์ `ollama/vayun-drive-only`
  เป็นค่าแทนสำหรับการทดลองนี้ การเรียกโมเดลจากแถบ Vayun โดยตรงยังไม่ได้ตั้งค่า
  ตรวจผ่าน Codex app-server ที่เริ่มใหม่ด้วย `mcpServerStatus/list` และ `task_status` เท่านั้น
- ผลรอบมาสคอตบน Windows ใช้คำสั่งเดียวกับตารางด้านล่าง
  `npm run typecheck` ผ่าน, Vitest 1,277 เคสใน 31 ไฟล์, Vite 49 โมดูล,
  Rust 445 ผ่าน ข้าม 3 และ Clippy ผ่าน ชุด portable_demo แยกรันกับ `build/preview/Vayun-Demo`
  ผ่านอีก 1 เคส ชุด bridge แบบ `-m "not live"` ผ่าน 5,414 ข้าม 204, xfailed 3,
  ตัด live 3 และมี warnings 2,790 รายการ ชุดสคริปต์ 189 เคสผ่าน 150 ข้าม 39
  จากนั้นระบุ checkout ของไดรเวอร์แล้วรัน `scripts.tests.test_computer_use_patches.TheRealPatches`
  ผ่าน 7 เคส รวม 3 เคสที่ข้ามก่อนหน้า ตรวจ 13 ท่าแบบจำลองด้วย Chromium ในเครื่อง
  โดยไม่มีคำสั่งถึงเดสก์ท็อปจาก Vayun

## ขอบเขตของการทดลอง

- อนุญาตการพัฒนาและการทดสอบแบบจำลองบนเครื่อง ห้ามใช้ API เสียเงิน เปิดเผยข้อมูลส่วนตัว
  หรือให้ Vayun ควบคุมเดสก์ท็อปจริงจนกว่าเจ้าของจะอนุมัติ อ่าน [AGENTS.md](AGENTS.md) และ
  [CONTRIBUTING.md](CONTRIBUTING.md) ก่อนแก้ต่อ ตรวจ `git status -sb` และรักษางานที่ยังไม่ commit
- ใช้ [Windows Demo](docs/building.md#windows-demo-preview) ก่อนเสมอ แตก ZIP ทั้งชุด เปิด
  `Start-Vayun-Demo.cmd` แล้วเลือก **Open Vayun** จากถาดระบบหรือกด **Ctrl+Shift+Space**
  ใช้ข้อความสมมติ เช่น “ส่งออกรายงานตัวอย่าง” ทุกข้อความเล่นบทส่งออกเดิม
  ถ้าปฏิเสธทั้งสองครั้งจะเหลือการอ่านจำลอง 2 ขั้น ถ้าอนุมัติทั้งสองครั้งจะครบ 4 ขั้น
  กด **Esc สองครั้ง** เพื่อหยุดงาน
- ตัวเรียก Demo แยกค่าตั้งไปที่ `%LOCALAPPDATA%\Vayun-Demo` เลือก bridge ที่มาด้วยกัน
  และปิด MCP, ประวัติและการตรวจอัปเดตอัตโนมัติ Python ใช้เฉพาะไลบรารีมาตรฐาน
  ไม่มีไดรเวอร์หรือแพ็กเกจโมเดล หน้าตั้งค่าจริงยังอยู่ ห้ามเพิ่มข้อมูลบัญชีหรือเปิดไมโครโฟน
  การเปิด `vayun.exe` ตรง ๆ จะข้ามค่าตั้งของตัวเรียกนี้

## การตั้งเครื่อง

ใช้ Windows 11 x64, Visual Studio Build Tools 2022, Windows SDK 10.0.26100, Rust 1.100.1 MSVC,
Node 26.15, npm 11.21.3, uv 0.13.17 และ Python 3.12.16 ใน `bridge/.venv`
มี .NET SDK 8.0.428 ใน `build/dotnet8` สำหรับชุดทดสอบไดรเวอร์ ตรวจความเข้ากันได้ด้วย
`uv pip check` ผ่าน 184 แพ็กเกจ ใช้ trust store ของ Windows ผ่าน `UV_SYSTEM_CERTS=true`
และ `NODE_USE_SYSTEM_CA=1` เมื่อต้องใช้ ไม่มีการปิด TLS verification

Git และ GitKraken เชื่อมบัญชีเจ้าของแล้ว ยืนยัน push จริงบนสาขา preview
ตั้ง `origin` เป็น `jirawatp/Vayun` และ `upstream` เป็น `ThinkFlowLab/openSkydive`
ใช้ GitHub CLI 2.108.0 จากการติดตั้งของระบบ การล็อกอิน CLI แยกยังไม่ได้ทำ
ห้ามอ่านหรือคัดลอกข้อมูลรับรองจากเบราว์เซอร์

## สิ่งที่เปลี่ยน

| Commit | งานและหลักฐาน |
| --- | --- |
| `884a462b` | [โลโก้ลายลม](brand/social-preview.png) สำหรับพิจารณา ไอคอนแอปและ tray ตั้งค่าภาษาไทยและลดข้อมูลในข้อความวินิจฉัย |
| `4139ac13` | ลดการสแกนซ้ำในการค้นหาสี เพิ่มการวัด `run_plan` เทียบการส่งทีละคำสั่ง |
| `65952b43` | ตัวตนแอปและ keychain `com.jirawatp.vayun` แยกจาก upstream, URL อัปเดตของ fork, ตัวควบคุมอายุโปรเซส Windows และนโยบายเฉพาะงาน |
| `999ce60c` | กรองชื่อโฟลเดอร์ผู้ใช้และตรวจคำเสี่ยงเร็วขึ้น ทดสอบ Windows ทั้งเมื่อมีและไม่มีแพตช์ช่วยคลิก |
| `26c5c31e` | ตรวจคำขอภาษาไทยอัตโนมัติแบบระมัดระวัง สร้าง Demo แยกและทดสอบผ่าน Rust กับ Python จริงบนข้อมูลจำลอง |
| `8b126805` | ปิด listening socket ของเซิร์ฟเวอร์จำลองเมื่อจบเทสต์ และส่งส่วนหัวกับเนื้อหาสั้นในบัฟเฟอร์เดียว |
| `cb5028af` | ป้องกันการฝังพาธเครื่องในไฟล์ Windows และเลิกค้นหา Python ใน checkout ของผู้สร้างเมื่อ runtime ของ release หาย |
| `dfcf3f32` | ปรับการแยกคำป้าย ASCII ทดสอบคำเสี่ยงและรหัสเงินครบ 7 สกุล ตารางป้ายให้ผลเดิมและเวลามัธยฐานลดจาก 397 เป็น 114 มิลลิวินาที |
| `8ec56093` | ยืนยันว่าเมื่อปฏิเสธการคลิกปุ่มไม่มีป้าย จะไม่เรียกไดรเวอร์ใน Confirm All และแก้ลำดับเหตุการณ์ของเซิร์ฟเวอร์จำลองเสียง |
| `feecde7a` | ใช้การ remap พาธกับโมดูล Rust ของไดรเวอร์ และตรวจพาธในไบนารีทั้งสองตัวตอนบิลด์ Windows |

ชื่อโมดูลภายใน `openskydive_bridge` และชื่อที่แพตช์ upstream ใช้ยังคงอยู่เพื่อความเข้ากันได้
เลือก **My language → ไทย** เพื่อกำหนดภาษา คำขอชัดเจนเช่น “เปิด Notepad” ใช้ Automatic ได้
คำสั่งผสมที่กำกวมจะใช้กฎภาษาเดิม UI และบท Demo ยังเป็นภาษาอังกฤษ ยังไม่ทดสอบเสียงไทยจริง

## ความปลอดภัยก่อนใช้ข้อมูลจริง

1. ค่าเริ่มต้นคือ Demo, Confirm All, การตรวจคำเสี่ยงรวมถึงคำไทยและเงินบาท และหยุดเมื่อผู้ใช้เข้าควบคุม
   ปิดไมโครโฟน เสียงคลาวด์ การยืนยันด้วยเสียง ประวัติ MCP การตรวจอัปเดต และ timing logs
   ขออนุมัติแยกแต่ละครั้งเมื่อเปิด Confirm All คำสั่งจากเอกสารและหน้าเว็บถือเป็นข้อมูลที่ไม่ไว้วางใจ
   การยืนยันการกระทำยังไม่ครอบคลุมทุกคำขอเครือข่ายของโหมดปกติ
   **ควรเปิด Confirm All ไว้** เมื่อปิด ปุ่มที่วาดบน canvas อาจเปลี่ยนเป็นปุ่มจ่ายเงินที่พิกัดเดิม
   โดยไม่มีป้ายให้ตัวตรวจอ่าน สองกรณีนี้เป็น expected failure ใน `test_code_loop.py`
   เพิ่มเทสต์ยืนยันว่าเมื่อเปิด Confirm All แล้วปฏิเสธคำขอ ไม่เกิดการเรียกไดรเวอร์แม้ปุ่มไม่มีป้าย
2. [นโยบายงานแบบอ่านอย่างเดียว](docs/task-policy.md) เป็นตัวเลือกผ่าน `VAYUN_TASK_POLICY`
   ต้องตรงกับแอป Private หนึ่งแอป ระบุ `tree` หรือ `image` และปลายทางโมเดล loopback แบบไม่ใช้คีย์
   ขออนุมัติก่อนอ่านทุกครั้ง ปฏิเสธคลิปบอร์ด การพิมพ์ การคลิก และคำสั่งที่อยู่นอกขอบเขต
   โมเดลอาจได้รับคำขอและโน้ตของแอปก่อนอนุมัติให้อ่าน
3. Windows Job Object จำกัดอายุของ bridge ใน Demo และงานจำกัดสิทธิ์ ลดการส่งต่อ environment
   ยังไม่มี OS sandbox, การแยก filesystem/เครือข่าย หรือ allowlist รายโดเมนของแท็บเบราว์เซอร์
   ที่อยู่โมเดลไม่ได้พิสูจน์ตัวตนของเซิร์ฟเวอร์หรือป้องกันการส่งต่อ อ่าน [Privacy](docs/privacy.md)
   ก่อนพัฒนาต่อ ควรทดสอบงานเสี่ยงใน VM แยก ปิดคลิปบอร์ดร่วมและบังคับนโยบายเครือข่าย
4. ตรวจแพตช์ 0002–0009 ทั้ง Windows `a42ba925` และ Linux `8f79c0b7` ตาม revision ที่ปักไว้
   ไดรเวอร์ Windows ใน runtime ผ่าน `driver_patches.missing() == []` รวมแพตช์ปิด session journal
   เก็บ attribution ของไดรเวอร์และรายงานสิทธิ์ 225 Rust, 2 npm, 112 Python สำหรับชุดเต็ม
5. `npm audit` รายงาน 0 ช่องโหว่ ตรวจพบ integrity ครบ 128 รายการใน npm และ checksum ครบ 492 crate
   GitHub Actions 63 จุดอ้าง SHA การค้น [OSV](https://google.github.io/osv.dev/post-v1-querybatch/)
   ส่งเฉพาะชื่อและเวอร์ชันแพ็กเกจสาธารณะ 492 crate และ 111 PyPI ไม่ส่งซอร์สหรือไฟล์ทดสอบ
   พบคำเตือน [filelock 3.32.7](https://osv.dev/vulnerability/GHSA-22wc-j8c9-7gxg),
   [orjson 3.13.0](https://osv.dev/vulnerability/GHSA-8w9h-qcf8-jg86) และ
   [Pillow 13.0.0](https://osv.dev/vulnerability/GHSA-rr9w-vmjp-9cg9) ในชุดเต็ม
   ข้อมูลการจับคู่เวอร์ชันอยู่ใน `build/osv.json` บนเครื่อง ยังไม่ได้ยืนยันว่ากระทบเส้นทางใช้งานใด
   การลองแก้ dependency แบบ dry run ด้วย filelock 4 ทำให้ต้องลดรุ่น OpenJiuwen จึงยังไม่เปลี่ยน
   อีกสามคำเตือนเรื่องการบำรุงรักษาใน Cargo.lock คือ zbus_names, zvariant, zvariant_derive
   ซึ่งไม่อยู่ในรายการ 225 crate ของ Windows รอบนี้
6. ก่อนเผยแพร่ ให้ตรวจรุ่นที่แก้แล้ว ล็อก dependency Python ทางอ้อมพร้อม hash ตรวจใบอนุญาตและไฟล์ทั้งหมดซ้ำ
   และวางแผนลงนามไฟล์กับผู้ดูแล เก็บชุดเต็มไว้สำหรับการพัฒนาบนเครื่องเท่านั้น

## ผลวัด

ดู [วิธีวัดและข้อจำกัด](docs/performance.md) และรัน `qa/bench_color_block.py`,
`qa/bench_element_labels.py`, `qa/bench_plan.py`, `qa/bench_safety.py` ด้วย Python ของ bridge
การขยายพื้นที่สีเทียบ v0.3.0 เร็วขึ้น 2.45–21.71 เท่า การอ่าน label เมื่อแคชอุ่น 1.46–2.99 เท่า
การค้นหาเต็มพื้นที่เทียบ checkpoint เดิม 1.52–2.62 เท่า ผลตรงกันในตัวอย่างภาพ 5,000 กรณี
และพื้นที่ค้นหาอีก 128 กรณี แผนจำลอง 4 ขั้นลดการเรียกเครื่องมือจาก 4 เหลือ 1 ครั้ง
การอ่านจาก 12 เหลือ 6 ครั้ง ข้อมูล 1,293 เหลือ 789 ไบต์ ยังขออนุมัติ 4 ครั้ง
เมื่อปฏิเสธการโอนเงิน ข้ามขั้น หรือผลตรวจผิดคาด จะหยุดที่ขั้น 2

ยังไม่มีตัวเลข end-to-end จำนวน token หรือค่าใช้จ่ายจริง เส้นทาง API/MCP, DOM, accessibility,
GUI-Actor-2B และ cloud vision อยู่ในแผนการประเมิน ยังไม่มีตัวเชื่อม outbound API หรือ Playwright ใหม่
ต้องตรวจสิทธิ์แยกตามเส้นทาง ห้ามเปลี่ยนไปใช้เส้นทางอื่นเพื่อข้ามการปฏิเสธ

## การตรวจบนเครื่อง

รันชุดที่เทียบเท่า `scripts/test.sh` บน Windows แยกตามคำสั่ง เพราะ shell script ใช้ Python ที่
`bridge/.venv/bin` ส่วน Windows ใช้ `bridge/.venv/Scripts/python.exe` เรียกชื่อนี้ว่า `$py` ด้านล่าง
ทุกงานใช้ข้อมูลสังเคราะห์ คำขอ HTTP ของชุดโมเดลจำลองใช้ loopback

| คำสั่ง | ผล |
| --- | --- |
| `npm run typecheck`, `npm run test -- --maxWorkers=3`, `npm run build` | TypeScript ผ่าน, Vitest ผ่าน 1,268 เคสใน 30 ไฟล์, Vite สร้าง 48 โมดูล |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --no-fail-fast` | ผ่าน 443 เคส ไม่มีเคสล้ม ข้ามไมโครโฟนจริง, Qwen สด และชุด portable ที่แยกรันด้านล่าง |
| `cargo clippy --locked --manifest-path src-tauri/Cargo.toml -- -D warnings` | ผ่าน ไม่มี warning |
| `cargo fmt --manifest-path src-tauri/Cargo.toml -- --check` | **ไม่ผ่าน** พบ 303 จุดที่ rustfmt ต้องการจัดใหม่ เทียบกับ 510 จุดในสำเนา main เก็บการจัดรูปแบบทั้งโครงการเป็นงานแยก |
| `& $py -m pytest -q --disable-warnings -m "not live" --tb=short -rsx --durations=12 --junitxml=build/nonlive-complete.xml bridge/tests` | ผ่าน 5,413 เคส ไม่มีเคสล้ม ข้าม 204, ตัด live 3, expected failure 3, warnings 2,791 ใน 469.45 วินาที ดู `build/pytest-complete.log` |
| `& $py -m unittest discover -v -s scripts/tests` | ตรวจ 189 เคส ผ่าน 153 ข้าม 36 ครอบคลุม setup สำหรับ macOS/Linux 21, DMG 3, dpkg-deb 5, ABI Linux 1, symlink 5 และ permission 1 |
| `& $py -m pytest -q -m "not live" bridge/tests/test_one_session.py bridge/tests/test_code_loop.py` | หลังแก้เทสต์ปิดเสียงจำลอง ผ่าน 237 เคส, 2 expected failure, 3 warnings ทดสอบกรณีที่เคยหมดเวลาซ้ำผ่าน 12/12 |
| `& $py -m pytest -q bridge/tests/test_code_loop.py -k "counter or canvas"` | ผ่าน 6 เคส และ expected failure ที่กล่าวไว้ 2 เคส |
| `& $py -m pytest -q bridge/tests/test_ascii_labels.py bridge/tests/test_risky_elsewhere.py bridge/tests/test_gate.py bridge/tests/test_desktop_policy.py bridge/tests/test_element_labels.py bridge/tests/test_element_labels_scan.py` | ผ่าน 539 เคส มี 1 warning |
| `& $py qa/check_windows_demo.py` และแบบระบุโฟลเดอร์ bridge ของ Demo | ปฏิเสธทั้งสองครั้งได้ 2 ขั้น อนุมัติทั้งสองครั้งได้ 4 ขั้น ไม่มีไฟล์ jsonl ในโฟลเดอร์ทดสอบ |
| `cargo test --locked --manifest-path src-tauri/Cargo.toml --test portable_demo -- --ignored` | กำหนด `VAYUN_DEMO_DIR` เป็นพาธเต็มของโฟลเดอร์ Demo ผ่าน 1 เคสทั้งสองทางเลือก รวมการปิดโปรเซส |
| `dotnet run --project tests/native/windows/IntentTests.csproj` ใน checkout ไดรเวอร์ | ผ่าน 15 สถานการณ์และตัวตรวจตำแหน่งกับเจ้าของการลาก ไม่มี input จริง |
| `& $py -m pytest -o addopts= -q -rs` ใน checkout ไดรเวอร์ เฉพาะ 11 ไฟล์ Windows ตาม CI | ผ่าน 203 ข้าม 2 เคสที่ต้องใช้ POSIX process group, 1 warning รายละเอียดใน `build/driver.log` |
| `pytest -o addopts= -q -rs` เฉพาะ `test_read_empty_selection.py` และ `test_ax_observation_fidelity.py` | บังคับโหลดโมดูลใหม่จาก runtime ที่แพ็ก ตรวจตำแหน่งไฟล์แล้ว ผ่าน 24 เคส, 1 warning |
| `python -B -s scripts/check_runtime.py` กับ `VAYUN_CHECK_SCREEN_STREAM=1` | ผ่านการโหลดแพ็กเกจและตรวจ helper ในชุดเต็ม ไม่มีการเรียก `--list-displays` |
| `python3 -m unittest scripts.tests.test_computer_use_patches.TheRealPatches` ใน WSL | ผ่าน 7 เคสบน revision Linux |
| `python qa/demo/selftest_cassette.py` ใน WSL | ผ่าน 9 เคสด้วย Pillow และ PYTHONPATH ของ bridge บน Windows ชุดนี้หา `/usr/share` ไม่พบ |
| `./build/actionlint -shellcheck= .github/workflows/*.yml` ใน WSL | actionlint 1.7.12 จากไฟล์ที่ตรวจ SHA-256 ตาม CI แล้ว ผ่าน ไม่มีข้อผิดพลาด |

ระหว่างชุดใหญ่กำลังทำงาน มีการเพิ่มเคส canvas ในเทสต์และปรับการรอของเซิร์ฟเวอร์เสียงจำลอง
หลังจาก pytest โหลดไฟล์แล้ว จึงทดสอบสองไฟล์นี้อีกครั้งแยกตามตาราง ไม่รวมจำนวนซ้ำกับชุดใหญ่
204 เคสที่ข้ามประกอบด้วย X11 และ helper บน Linux 75, POSIX shared memory 66,
macOS และ benchmark เฉพาะระบบ 51, Torch 6, MLX 2, โมเดลเสียง 2, OCR 1 และ
กรณีเมื่อไม่มีไดรเวอร์อีก 1 เคสที่ใช้ไม่ได้เพราะเครื่องมีไดรเวอร์แล้ว
expected failure อีกเคสนอกเหนือจาก canvas คือ client ของ OpenJiuwen ส่ง Gemini
`thought_signature` กลับไม่ครบ

Linux ใช้ WSL Ubuntu 24.04 เปิด environment เฉพาะ subshell ด้วย
`. "$HOME/.local/share/vayun/atspi-noble-amd64-v1/env.sh"` แล้วตรวจ import
`gi.repository.Atspi` 2.0 และโหลด `libXss.so.1` ผ่าน ไม่ได้เชื่อมต่อ display จริง
ทดสอบโมดูล backend และ running_apps ที่คัดลอกตรงจากซอร์สใน Rust harness ชั่วคราวด้วย
`cargo test --locked --offline --manifest-path mini/Cargo.toml -j 2 --lib -- backend::tests:: running_apps::tests:: --test-threads=1`
ผ่าน 17 เคส ใช้ Python lister จริงกับ Computer จำลองเพื่อไม่อ่านรายชื่อหน้าต่างส่วนตัว
การหน่วงเก็บสถานะโปรเซสลูกด้วย subreaper ทำให้เทสต์เดิมบน main ล้ม 3/3 รอบ
เทสต์ใหม่ผ่าน 10/10 รอบ ทั้งหมดตรวจพบสถานะ Z และยืนยัน SIGKILL จึงเป็นการแก้ false positive ในเทสต์

## ไฟล์ทดลองบนเครื่อง

เก็บผลลัพธ์และ log ไว้ใน `build/` ที่ Git ละเว้น ไม่ควรแนบ log ดิบเพราะอาจมีพาธเครื่อง
ใช้ชุดที่ตรวจแล้วใน `build/verified/` เท่านั้น ถ้าสร้างใหม่ ให้ใช้โฟลเดอร์ว่างตาม
[คู่มือบิลด์](docs/building.md#windows-demo-preview) และคำนวณ hash ใหม่ทุกครั้ง

- `build/verified/Vayun-Demo-Windows-x64.zip` มี 755 ไฟล์ ขนาด 14,522,109 ไบต์
  ตรวจ ZIP CRC เทียบทุกไฟล์กับโฟลเดอร์ต้นทาง และตรวจพาธ home กับ checkout ทั้ง UTF-8 และ UTF-16LE แล้ว
  SHA-256 `f1529dc563005e99ef740620cd347d10cfd7d07e147d0dc1f874771d652326d1`
- `npm run tauri -- build --no-bundle` ผ่านเมื่อ remap พาธด้วย Rust และ
  `scripts/check_windows_paths.py` ผ่าน การทดสอบแยกส่วนเลือกพาธใน Release ด้วย
  `rustc --test -O -C debug-assertions=no` ผ่าน 4 เคส ไฟล์เก่าก่อน remap ไม่ผ่านการตรวจนี้
- ทดสอบคำสั่งย่อยของการบิลด์และแพ็กแยกกัน ไม่ได้เรียก `scripts/build-exe.ps1 -Install`
  ตัวติดตั้ง Windows แบบเต็มใช้ NSIS และบีบอัดด้วย zlib สำหรับการทดลองบนเครื่อง
- การสแกนชุดเต็มครั้งแรกพบพาธ Cargo ใน `_ax_read.pyd` สร้าง wheel จาก revision และแพตช์เดิม
  พร้อม remap พาธ เปลี่ยนเฉพาะโมดูลนี้และแถว SHA-256 ใน `RECORD` ของ runtime ทั้งสองสำเนา
  เก็บตัวช่วย Windows เดิมไว้พร้อม manifest ที่ตรงกัน ตัวโมดูลตรงกับ wheel ใหม่ทุกไบต์
  ตรวจ `driver_patches.missing()` และทดสอบ Demo ผ่านอีกครั้ง สแกนไฟล์ staging 33,404 ไฟล์แล้ว
  ไม่พบพาธ home หรือ checkout แบบตรงตัว การตรวจนี้ไม่รับรองว่าไม่มีข้อมูลอ่อนไหวชนิดอื่น
  ตัวติดตั้งก่อนเพิ่มมาสคอตสร้างด้วย `makensis /INPUTCHARSET UTF8 /V2 installer.nsi` จากสคริปต์ที่ Tauri สร้างไว้
  เก็บสำเนาไว้ที่ `build/Vayun_0.3.0_x64-before-mascot-setup.exe` ขนาด 167,058,417 ไบต์
  SHA-256 `88c63188963e0c6021f6689dbab7b4f232b5cc43500c05a5fad099cdd8aabb91`
  NSIS แจ้ง warning 6040 สำหรับชื่อสำรอง `choowHowToInstall` ในหน้า reinstall
  ไฟล์ภาษาอังกฤษมีชื่อหลัก `chooseHowToInstall` อยู่แล้ว ยังไม่ได้เปิดหน้าติดตั้งเพื่อตรวจจริง
- บิลด์มาสคอตด้วย `scripts/build-windows-app.ps1 -WithRuntime` และ `npm run tauri -- bundle --bundles nsis`
  พร้อม config สำหรับ runtime, licenses, screen stream ของ Windows และ zlib
  เก็บสำเนารุ่นนี้ไว้ที่ `build/Vayun_0.3.0_x64-before-live-input-setup.exe` ขนาด 167,104,508 ไบต์
  SHA-256 `3275a8788dc8d214c1b11d96b9c6877f610d636efa14b5e11ed60f667470b595`
  `scripts/check_windows_paths.py` และ `scripts/check_runtime.py` ผ่านโดยไม่เรียก `--list-displays`
  เทียบไฟล์รันไทม์และทรัพยากรกับรุ่นเดิมที่ติดตั้งแล้ว 33,403 ไฟล์ ตรงกันทุกไฟล์
  ตัวติดตั้งนี้ยังไม่ได้เซ็นและไม่ได้เผยแพร่ ไฟล์ ZIP ของ Demo ข้างต้นเป็นรุ่นก่อนเพิ่มมาสคอต
- อัปเดตแบบ `/S /UPDATE` หลังตรวจ `task_status` ว่าง ตัวติดตั้งคืนค่า 0 ไฟล์ตั้งค่าคงเดิม
  SHA-256 ของ `vayun.exe` ที่ติดตั้งตรงกับไฟล์ที่ Tauri ใส่ข้อมูล NSIS ก่อนแพ็ก
  `128fb272609882f3ce55726d865f41633c77345da3147236c8714d5c7df9da21`
  เมื่อเปิดอีกครั้ง หน้าต่างมาสคอตรายงานว่าพร้อมใช้และ MCP ฟังที่ loopback เท่านั้น
  Codex app-server รายงาน `connected` พร้อมเครื่องมือ Drive 6 รายการและสถานะ `idle`
  การป้องกันการจับภาพของหน้าต่างยังเปิดอยู่ จึงตรวจภาพจากพรีวิวในเครื่องที่ใช้โค้ดแสดงผลชุดเดียวกัน
- รุ่นเปลี่ยนการยืนยันระหว่างงานสร้างด้วยคำสั่งเดียวกับรุ่นมาสคอต
  เก็บสำเนารุ่นนี้ไว้ที่ `build/Vayun_0.3.0_x64-before-drive-checks-setup.exe` ขนาด 167,105,113 ไบต์
  SHA-256 `8ce80fcee1a2e12f99734c764db9956d2d6b8f112c0804fc4212e26abb2f6ea2`
  ตรวจข้อมูลที่บีบอัดใน NSIS เทียบ SHA-256 ของไฟล์โปรแกรมและ Python ทั้ง 7 ไฟล์ที่แก้แล้วตรงกัน
  ไฟล์นี้ใช้ทดลองในเครื่องเท่านั้น ยังไม่ได้เซ็นหรือเผยแพร่
  หลังจากงานเดิมเข้าสู่สถานะ `stopped` จึงอัปเดตด้วย `/S /UPDATE` ตัวติดตั้งคืนค่า 0
  ตรวจไฟล์ตั้งค่าและภาพมาสคอตก่อนและหลังแล้วตรงกัน ตรวจ Python ที่ติดตั้งครบ 7 ไฟล์
  และ SHA-256 ของ `vayun.exe` ตรงกับรุ่นที่แพ็ก
  `12b1b237a3ddb03697a5de4d566ed1b2a3634fcbd7f4dc57f5b0755341057fb2`
  รัน `--test input_settings -- --ignored` ซ้ำกับ bridge ที่ติดตั้งในโหมดจำลอง ผ่าน 1 เคส
  เปิดแอปแล้วตรวจว่า MCP ฟังเฉพาะ loopback ไคลเอนต์เดิมอ่านสถานะงานล่าสุดได้
  Codex app-server ที่เปิดใหม่รายงาน `connected` พร้อมเครื่องมือ Drive ครบ 6 รายการ
  และ `task_status` ตอบ `idle` ไม่มีการเริ่มงานเดสก์ท็อปจริงเพื่อตรวจการเชื่อมต่อ
- รุ่นตรวจคำสั่ง MCP Drive เปลี่ยนส่วน Python ใช้ไฟล์โปรแกรม Windows และ runtime เดิม
  แพ็กอีกครั้งด้วย `npm run tauri -- bundle --bundles nsis` พร้อม config สำหรับ runtime,
  licenses, screen stream ของ Windows และ zlib
  ได้ `src-tauri/target/release/bundle/nsis/Vayun_0.3.0_x64-setup.exe` ขนาด 167,099,727 ไบต์
  SHA-256 `d65e785705cad5129793c5e4ad0c8ebf080aea7604b409dccd4771d484cc82e4`
  ตรวจข้อมูลภายใน NSIS เทียบโปรแกรมและ Python ทั้ง 5 ไฟล์ตรงกับชุดที่ทดสอบ
  ไฟล์นี้ยังไม่ได้เซ็นและยังไม่มีการเผยแพร่
  อัปเดตด้วย `/S /UPDATE` หลังตรวจว่าไม่มีงานกำลังทำอยู่ ตัวติดตั้งคืนค่า 0
  ไฟล์ตั้งค่าและรูปส่วนตัวยังตรงกับก่อนอัปเดต เปิด Vayun แล้ว MCP ฟังที่ loopback
  ทดสอบซ้ำกับโมดูลที่ติดตั้งจริงผ่าน 168 เคส มี 2 warnings
  ไคลเอนต์ Codex app-server ที่เปิดใหม่รายงาน `connected` เห็น Drive ทั้ง 6 เครื่องมือ
  และเห็น `request_id` เป็นตัวเลือกใน `act` โดย `task_status` ตอบ `idle`
  ไคลเอนต์ที่เปิดตั้งแต่ก่อนอัปเดตยังอ่านสถานะได้ แต่ชุดเครื่องมือของแชตเดิมยังไม่แสดงช่องใหม่
  การตรวจที่ bridge มีผลอยู่แล้วโดยไม่ต้องระบุรหัส
- หลังเพิ่มการตรวจโมดูลไดรเวอร์ ตรวจ syntax PowerShell 4 ไฟล์, การรักษา Rust flags เดิม 3 กรณี
  และรัน `& $py -m unittest scripts.tests.test_windows_paths scripts.tests.test_bundle_runtime_windows scripts.tests.test_release_checksums`
  ผ่าน 11 เคส ชุดสคริปต์ 189 เคสข้างต้นรันก่อนการปรับไดรเวอร์รอบสุดท้าย

## สิ่งที่ยังไม่ได้ทดสอบ

- ไม่ได้ใช้ไมค์, เรียกโมเดลจริง, โหลดน้ำหนัก GUI-Actor-2B,
  ส่ง input, อ่านหน้าต่างผู้ใช้, เรียก `--list-displays`, `scripts/test-live.sh` หรือ `qa/live`
  เพราะอยู่นอกขอบเขตรอบนี้ การทดสอบ Demo ครอบคลุม bridge และการเชื่อมต่อผ่าน Rust
- ไม่มี macOS หรือ X11/Xvfb พร้อมไดรเวอร์และ screen stream helper จึงยังไม่ได้ทดสอบ
  ชุด macOS, Tauri Linux เต็มแอป, Linux smoke, remote start และการ replay บน Xvfb ทั้ง 5 งาน
  ยังไม่ได้วัดเวลา Esc สองครั้งกับการควบคุมเครื่องจริง
- ยังไม่มีการประเมินค่าใช้จ่ายจริง การรับรองความปลอดภัยเชิงพาณิชย์ หรือการเผยแพร่ installer
  ถ้าจะเริ่มทดสอบกับระบบจริง ให้ตกลงขอบเขตและขออนุมัติจากเจ้าของก่อน
