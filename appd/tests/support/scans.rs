//! A PDF with pages that are pictures, read by Bate's own engine in the limits of a new bot.

use super::*;

/// The engine built beside the service under test.
pub fn agentcore() -> std::path::PathBuf {
    Path::new(env!("CARGO_BIN_EXE_appd")).with_file_name("agentcore")
}

/// A PDF of three pages: one of text, one that is a picture of the words `TILE HILL` and claims to
/// be 2,000,000 points wide, and one that is empty.
fn scan() -> Vec<u8> {
    let (width, height) = (400usize, 100usize);
    let mut pixels = vec![b'f'; width * height * 2];
    let mut bar = |x: usize, y: usize, w: usize, h: usize| {
        for row in y..y + h {
            let at = (row * width + x) * 2;
            pixels[at..at + w * 2].fill(b'0');
        }
    };
    for (n, letter) in "TILE HILL".chars().enumerate() {
        let x = 40 + n * 34;
        match letter {
            'T' => {
                bar(x, 30, 24, 6);
                bar(x + 9, 30, 6, 40);
            }
            'I' => bar(x + 9, 30, 6, 40),
            'L' | 'E' | 'H' => bar(x, 30, 6, 40),
            _ => {}
        }
        match letter {
            'L' => bar(x, 64, 24, 6),
            'E' => [30, 47, 64].into_iter().for_each(|y| bar(x, y, 24, 6)),
            'H' => {
                bar(x + 18, 30, 6, 40);
                bar(x, 47, 24, 6);
            }
            _ => {}
        }
    }
    let stream = |head: &str, body: &[u8]| {
        let mut out = format!("<< {head} /Length {} >> stream\n", body.len()).into_bytes();
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendstream");
        out
    };
    let objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 6 0 R 9 0 R] /Count 3 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F 5 0 R >> >> >>".to_vec(),
        stream("", b"BT /F 14 Tf 60 700 Td (Real words, kestrel 4471) Tj ET"),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 2000000 500000] /Contents 7 0 R /Resources << /XObject << /P 8 0 R >> >> >>".to_vec(),
        stream("", b"2000000 0 0 500000 0 0 cm /P Do"),
        stream(
            &format!("/Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /ASCIIHexDecode"),
            &pixels,
        ),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] >>".to_vec(),
    ];
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let mut table = String::from("0000000000 65535 f \n");
    for (n, object) in objects.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", pdf.len()));
        pdf.extend_from_slice(format!("{} 0 obj\n", n + 1).as_bytes());
        pdf.extend_from_slice(object);
        pdf.extend_from_slice(b"\nendobj\n");
    }
    let (at, count) = (pdf.len(), objects.len() + 1);
    pdf.extend_from_slice(
        format!("xref\n0 {count}\n{table}trailer << /Size {count} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n")
            .as_bytes(),
    );
    pdf
}

/// What the model is given for its one `read` of `name`.
fn result(requests: &std::sync::mpsc::Receiver<Value>) -> String {
    requests.recv_timeout(TIMEOUT).unwrap();
    // The first time on a Mac, the system makes its models ready.
    let after = requests.recv_timeout(Duration::from_secs(450)).unwrap();
    let said = after["messages"].as_array().unwrap().last().unwrap();
    said["content"].as_str().unwrap().to_owned()
}

#[test]
fn a_bot_in_its_folder_reads_the_picture_in_a_pdf_and_keeps_the_text_of_the_other_page() {
    let home = home("scan");
    let (_service, mut w, bot, requests) = own_engine(
        &home,
        vec![
            tool_call_chunk("r", "read", json!({"path": "scan.pdf"})),
            json!({"choices": [{"index": 0, "delta": {"content": "Read."}}]}),
        ],
    );
    fs::write(bot_dir(&home, &bot).join("scan.pdf"), scan()).unwrap();
    w.ok("prompt", json!({"bot": bot, "nonce": "n1", "text": "go"}));
    let said = result(&requests);
    assert!(said.contains("Real words, kestrel 4471"), "{said}");
    assert!(said.contains("[page 3: empty]"), "{said}");
    // A virtual Mac has no neural engine: it may recognise nothing, and then says so.
    let virtual_mac = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.hv_vmm_present"])
        .output()
        .is_ok_and(|said| said.stdout == b"1\n");
    let recognised = said.contains("[page 2: read from a picture") && said.contains("HILL");
    let refused = said.contains("the text recognition of macOS did not work");
    assert!(recognised || (virtual_mac && refused), "{said}");
}

/// The engine program is a stand-in when it looks at pictures: it is ready, and done, when the test
/// says so. Everything else the real one does, without the limits of a bot, which know only the
/// stand-in.
#[test]
fn a_recognition_that_is_not_ready_is_told_once_and_a_slow_look_or_a_stopped_one_is_not() {
    build_engine();
    let home = home("scan-preparing");
    let read = |call| tool_call_chunk(call, "read", json!({"path": "scan.pdf"}));
    let (url, requests) = scripted_model(vec![
        read("r1"),
        read("r2"),
        json!({"choices": [{"index": 0, "delta": {"content": "Read."}}]}),
    ]);
    let (ready, done) = (home.join("ready"), home.join("done"));
    let program = home.join("slow-engine");
    let real = agentcore();
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = __scan ] || exec '{}' \"$@\"\ncat > /dev/null\n\
         until [ -e '{}' ]; do sleep 0.05; done\necho\n\
         until [ -e '{}' ]; do sleep 0.05; done\n\
         echo '{{\"page\":2,\"text\":\"TILE HILL\"}}'\n",
        real.display(),
        ready.display(),
        done.display(),
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let _service = Service::start_with(&home, |c| {
        c.env("APPD_ENGINE", &program)
            .env_remove("BATE_MODEL_API_KEY")
            .env("BATE_MODEL_BASE_URL", &url);
    });
    let mut w = Window::connect(&home);
    let bot = w.create_bot();
    w.ok("set_model", json!({"bot": bot, "model": "m1"}));
    w.ok("set_disk_access", json!({"bot": bot, "wholeDisk": true}));
    fs::write(bot_dir(&home, &bot).join("scan.pdf"), scan()).unwrap();
    let notices = |w: &mut Window| -> Vec<Value> {
        let open = w.ok("open_bot", json!({"bot": bot}));
        (open["history"].as_array().unwrap().iter())
            .filter(|row| row["entry"]["type"] == "notice")
            .map(|row| row["entry"]["text"].clone())
            .collect()
    };
    // Stopped before it is ready.
    w.ok("prompt", json!({"bot": bot, "nonce": "n1", "text": "go"}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "tool_start");
    w.ok("abort", json!({"bot": bot}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    std::thread::sleep(Duration::from_secs(6));
    assert!(notices(&mut w).is_empty());

    w.ok("prompt", json!({"bot": bot, "nonce": "n2", "text": "go"}));
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "notice");
    fs::write(&ready, "").unwrap();
    // Ready, and still looking.
    std::thread::sleep(Duration::from_secs(6));
    fs::write(&done, "").unwrap();
    w.wait_for(|f| f["type"] == "transcript" && f["entry"]["type"] == "turn_end");
    assert_eq!(
        notices(&mut w),
        ["Preparing text recognition, this can take a few minutes."]
    );
    let model: Vec<Value> = requests.try_iter().collect();
    let said = model.last().unwrap()["messages"].to_string();
    assert!(said.contains("TILE HILL"), "{said}");
}
