# Vayun · คู่มือทำต่อบน Windows

เขียนเมื่อ 28 ธันวาคม 2026 หลังรอบ 20 ใช้ตอนย้ายงานจากคลาวด์กลับมาที่เครื่อง Windows
เป้าหมายคือ **จบ Phase 2** ไม่มี Python และ C# ในแอปกับแพ็กเกจ Windows x64 แล้วจึงปรับประสิทธิภาพ
macOS และ Linux ยังใช้ bridge Python ตามเดิม อย่าลบ `bridge/openskydive_bridge`

## ตอนนี้อยู่ตรงไหน

- โค้ดล่าสุดอยู่ที่สาขา `claude/awesome-albattani-1np5rz` ต่อจาก `vayun/preview` โดยตรง
- แพ็กเกจ Windows ไม่มี Python และไม่มี C# แล้ว แต่ **ยังไม่เคยสร้างหรือรันบน Windows จริง**
  ผลเทสต์ทั้งหมดมาจาก Linux และ Wine
- ความก้าวหน้าเทียบทั้ง Phase อยู่หัวข้อแรกของ [HANDOFF.md](HANDOFF.md)
  ผลตรวจล่าสุดอยู่ใน [รอบ 20](qa/windows-runtime/migration-20.md)
- แผนของงานที่เหลืออยู่ใน [qa/windows-runtime/next](qa/windows-runtime/next/README.md)

## ก่อนเริ่ม

1. อ่าน [AGENTS.md](AGENTS.md), [CONTRIBUTING.md](CONTRIBUTING.md), หัวข้อบนสุดของ [HANDOFF.md](HANDOFF.md) และไฟล์นี้
2. ใน checkout เดิมตรวจ `git status --short --branch` และ `git stash list` ก่อน
   งานที่ค้างในเครื่องเป็นของผู้ใช้ ห้ามลบ ห้าม reset ห้ามเขียนทับ
3. ทำงานใน worktree ใหม่ ของเดิมจะไม่ถูกแตะ

```powershell
git fetch origin claude/awesome-albattani-1np5rz
git worktree add -b vayun/windows-verify ..\Vayun-windows origin/claude/awesome-albattani-1np5rz
Set-Location ..\Vayun-windows
git log -5 --oneline
npm ci
```

## ใครทำส่วนไหน

ตอนเขียนไฟล์นี้คลาวด์ยังทำรอบ 21 อยู่ โค้ดส่วนนั้นยังไม่อยู่ใน GitHub

| งาน | แผน |
|---|---|
| คืนพฤติกรรมที่ Python ทำได้แต่ Rust ยังขาด และเริ่มงานระหว่างพูด | [round-21.md](qa/windows-runtime/next/round-21.md), [parity.md](qa/windows-runtime/next/parity.md) |
| หลักฐานของโหมด "ใช้เฉพาะภาพที่มองเห็น" และรีวิวหลังรวม | [migration-20.md](qa/windows-runtime/migration-20.md#not-done) |

- **ถ้าคลาวด์ยังทำอยู่** บน Windows ทำเฉพาะหัวข้อ "ลำดับงานบน Windows" ในสาขา `vayun/windows-verify`
  แก้บั๊กที่เจอเฉพาะบน Windows ได้ แต่ไม่เริ่มงานในตารางนี้ และไม่ push ทับสาขาของคลาวด์
- **ถ้าผู้ใช้บอกว่าหยุดคลาวด์แล้ว** fetch อีกครั้ง ดูว่า HANDOFF.md มีรอบ 21 หรือยัง
  ส่วนที่ยังไม่มีให้ทำเองจากแผน

## ลำดับงานบน Windows

ทำทีละข้อ รายงานคำสั่งกับผลจริง ข้อที่ไม่ได้รันให้บอกว่าไม่ได้รัน

1. **เตรียมเครื่อง** สร้าง [ตัวคุมทรัพยากร](native/guard/README.md) ใน worktree ใหม่ แล้วสร้างไฟล์เสียงที่ตรึงรุ่นไว้

   ```powershell
   scripts\provision-windows-native-deps.ps1 -Name native-deps-01
   ```

2. **คอมไพล์และเทสด้วย MSVC** ครั้งแรกของโค้ดชุดนี้ อ่าน[เรื่องแรม](#เรื่องแรมตอนคอมไพล์)ก่อน
   รันคำสั่งผ่านตัวคุมทรัพยากรทีละงาน เริ่มที่ `clippy` เพราะใช้แรมน้อยกว่าเทส

   ```powershell
   $env:CARGO_BUILD_JOBS = 1; $env:CARGO_INCREMENTAL = 0
   $env:CARGO_PROFILE_DEV_DEBUG = 0; $env:CARGO_PROFILE_TEST_DEBUG = 0
   cargo clippy --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --tests -- -D warnings
   cargo test --locked --manifest-path src-tauri/Cargo.toml --features native-runtime --lib --test mcp_mode --no-fail-fast -- --test-threads=1
   npx tsc --noEmit
   npx vitest run --maxWorkers=1
   ```

   เทสที่ต้องใช้เมาส์กับหน้าจอจะข้ามตัวเองบนเครื่องคนใช้ เคอร์เซอร์ต้องไม่ขยับ
   ห้ามตั้ง `VAYUN_TESTS_USE_THIS_DESKTOP` บนเครื่องนี้
   เทสสองกลุ่มที่ต้องดูก่อนคือ `native_voice::transport::quiet` (การปิดซ็อกเก็ตเสียง) และ `picture::tests` (ตัวบีบ JPEG)
3. **เทสสคริปต์แพ็กเกจ** รัน `scripts/tests/test_*.ps1` ทั้ง 10 ไฟล์ด้วย PowerShell 7
   สองไฟล์ที่ไม่เคยรันคือ `test_stage_windows_native_deps.ps1` และ `test_package_windows_demo.ps1`
4. **สร้างตัวติดตั้งโดยไม่ติดตั้ง** `scripts\build-exe.ps1` ห้ามใส่ `-Install`
   จดขนาด `vayun.exe` เทียบกับ 15,017,472 ไบต์ของรุ่นอ้างอิง บนคลาวด์ได้ 20,446,720 ไบต์
   (GNU ตัด symbol แล้ว) ถ้า MSVC ยังใหญ่กว่า แถวนี้ไม่ผ่านจนกว่าจะปรับตาม WP1 ใน optimize.md
   แม้แพ็กเกจรวมจะเล็กลงมาก
5. **สร้างรุ่นต้นเฟสสำหรับวัด** ตาม [phase-bench.md](qa/windows-runtime/phase-bench.md)
   - ต้น Phase 1 คือ `70aabdfafb1513f54b5112568661c4c000f26b0c`
   - ต้น Phase 2 คือ `1914c1e5168b2acd054f0b2a4dd48a9870348100`
   - รุ่นต้น Phase 2 ยังมีไดรเวอร์ C# จึงต้องใช้ `build\native-deps-01` ชุดเดิมจาก checkout เก่า
     (มีทั้งไดรเวอร์และไฟล์เสียง) คัดลอกไปไว้ใน worktree ของรุ่นนั้น ชุดใหม่จากข้อ 1 มีเฉพาะไฟล์เสียง
   - ลองวัดหนึ่งบล็อกก่อน ถ้าทุกบรรทัดขึ้น `ok` จึงถือว่าชุดวัดใช้ได้ การวัดเต็มรอรุ่นจบเฟส
6. **ตรวจกับแอปจริง ต้องขออนุญาตผู้ใช้ก่อนทุกครั้ง** ใช้หน้าต่างทดสอบ ไม่ใช้งานจริงของผู้ใช้
   1. อ่าน Notepad แล้วคลิกและพิมพ์หนึ่งครั้ง ภาพต้องครบหน้าต่าง คลิกต้องลงจุดที่อนุญาต
      ถ้าทุกหน้าต่างถูกปฏิเสธว่าป้องกันการจับภาพ ให้ดูข้อ Y5 ใน round-21.md
   2. Task Manager ระหว่างอ่านและคลิก ต้องเห็นแค่ `vayun.exe` กับ WebView2 และไม่เหลืออะไรหลังปิด
   3. กด Stop กลางการลาก และสลับปุ่มเมาส์ซ้ายขวา ต้องไม่มีปุ่มค้าง
   4. รายการปุ่มของ Explorer กับ Chrome ช่องรหัสผ่านต้องไม่มีข้อความหรือความยาว
   5. จอสองจอที่ขนาดตัวอักษรไม่เท่ากัน และหน้าจอล็อก
   6. เสียงบนคลาวด์กับผู้ให้บริการจริง เฉพาะเมื่อผู้ใช้อนุญาตให้ใช้คีย์ ไมค์ และค่าใช้จ่าย

   รายการเต็มอยู่ใน [rust-driver.md](qa/windows-runtime/rust-driver.md#what-needs-real-windows)
   และ [driver-cases.md](qa/windows-runtime/driver-cases.md)
7. **หลังรอบ 21 รวมแล้ว** ทำ [บิลด์ Windows แบบเดียว](qa/windows-runtime/next/one-build.md)
   แล้ว[ปรับประสิทธิภาพ](qa/windows-runtime/next/optimize.md) แล้ววัดเต็มทั้งสองเฟส

## เรื่องแรมตอนคอมไพล์

ตัวคุมทรัพยากรให้ทั้งงานใช้แรมได้ 1,920 MiB, CPU 10% และเวลา 900 วินาที โค้ดตอนนี้ใหญ่กว่านั้น
วัดบนคลาวด์ด้วยเป้าหมาย `x86_64-pc-windows-gnu` คอมไพล์ทีละงานและไม่เก็บ debug symbol ในบิลด์เทส

| บิลด์ของ `6c308e5` | แรมสูงสุดของ `rustc` ตัวเดียว |
|---|---:|
| เทสเฉพาะกลุ่ม `native-runtime,qa-agent` | 2,696 MiB |
| เทสเฉพาะกลุ่ม `native-runtime,qa-shell` | 2,291 MiB |
| เทสทั้งชุดในไฟล์เดียว `native-runtime` | 2,869 MiB |
| แอป release | 2,988 MiB (ทั้งบิลด์ 573 วินาทีโดยไม่จำกัด CPU) |

MSVC อาจให้ตัวเลขต่างจากนี้ แต่ให้คาดว่าเพดานเดิมไม่พอแม้แบ่งเทสเป็นสองกลุ่มตาม
[รอบ 12](qa/windows-runtime/migration-12.md#running-all-the-tests-on-a-low-memory-host)

- ถามผู้ใช้ก่อนคอมไพล์ครั้งแรก ข้อเสนอคือเพิ่มเพดานแรมเป็น 6 GiB และเวลาเป็น 60 นาที
  **เฉพาะงานคอมไพล์** ส่วนการวัดแอปยังใช้เพดานเดิม
- ห้ามแก้เพดานใน `native/guard/src/main.rs` หรือ `scripts/test_windows.py` เองโดยไม่ได้รับคำตอบ
- ระหว่างรอคำตอบทำข้อ 1, ข้อ 3 และเทสหน้าเว็บของข้อ 2 ได้

## สิ่งที่ห้ามเปลี่ยน

- ห้ามแก้ `main` ห้าม force push ห้ามเปิด PR และห้ามติดตั้งแอปจนกว่าผู้ใช้จะสั่ง
- ไม่ลดความเข้มของ `gate.py`, `arbiter.py`, `hands_off.py`, `scope.py` และเทสของไฟล์เหล่านี้
- การถามก่อนส่งข้อมูลและก่อนส่งอินพุต ข้อความขออนุญาตต้องตรงกับสิ่งที่ส่งจริง
- คีย์ไม่อยู่ในบันทึก เหตุการณ์ ข้อผิดพลาด หรือเทส ปลายทางเครือข่ายใหม่ลงใน [privacy.md](docs/privacy.md)
- ไม่ใช้ API จริง คีย์ ไมค์ ลำโพง หน้าจอ หรืออินพุตจริงโดยไม่มีคำอนุญาตใหม่
- ถอดของเดิมให้ครบก่อนค่อยปรับประสิทธิภาพ และทุกค่าต้องดีกว่าต้นเฟส
- อัปเดต HANDOFF.md เป็นภาษาไทยทุกครั้งก่อนหยุดงาน

## เรื่องที่รอผู้ใช้ตัดสิน

1. เพดาน CPU 10% และแรม 1,920 MiB ตอนคอมไพล์บน Windows ดูหัวข้อเรื่องแรม
2. งานตรวจไดรเวอร์บนเครื่อง Windows ของ GitHub (`windows-desktop.yml`) เริ่มได้เมื่อมี PR
   หรือเมื่อไฟล์นี้อยู่ใน `main` ตอนนี้ห้ามทั้งสองอย่าง ทางที่กระทบน้อยที่สุดคือ draft PR เข้า `vayun/preview`
3. รุ่น Rust ถามก่อนคลิกและพิมพ์ทุกครั้ง แม้ปิดสวิตช์ "ถามก่อนคลิกหรือพิมพ์ทุกขั้นตอน"
   รุ่น Python ถามเฉพาะขั้นที่เสี่ยง
4. `locate` บน Windows ใช้ CPU อย่างเดียว ทาง GPU ผ่าน PyTorch หายไปพร้อม Python
5. ค่าที่ทำให้ดีขึ้นไม่ได้เพราะเป็นโค้ดเดียวกันทั้งสองรุ่น จะยอมให้เท่าเดิมได้หรือไม่
