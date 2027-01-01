//! A PDF with pages that are pictures, read by Bate's own engine in the limits of a new bot.

use super::*;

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
