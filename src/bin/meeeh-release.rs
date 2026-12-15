//! meeeh release tool (development only, never shipped).
//!
//!   meeeh-release keygen <private-key-file> <public-key-file>
//!       New ECDSA P-256 signing key (hex). Keep the private key secret (GitHub secret MEEEH_SIGNING_KEY).
//!   meeeh-release manifest <meeeh.exe> <version> <update.json>
//!       Writes the update description (version, size, SHA-256).
//!   meeeh-release sign <file> <file.sig>
//!       Signs a file with the key in the MEEEH_SIGNING_KEY environment variable (hex).
//!   meeeh-release verify <file> <file.sig> <public-key-file>

#[path = "../crypto.rs"]
#[allow(dead_code)]
mod crypto;
#[path = "../util.rs"]
#[allow(dead_code)]
mod util;

fn hex_decode(s: &str) -> Vec<u8> {
    let s = s.trim();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("not a hex string")).collect()
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(1)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("keygen") if a.len() == 3 => {
            if std::path::Path::new(&a[1]).exists() {
                die("The private key file already exists; refusing to overwrite it.");
            }
            let (private, public) = crypto::ecdsa_p256_generate().unwrap_or_else(|e| die(&e));
            std::fs::write(&a[1], crypto::hex(&private)).unwrap_or_else(|e| die(&e.to_string()));
            std::fs::write(&a[2], crypto::hex(&public)).unwrap_or_else(|e| die(&e.to_string()));
            println!("Signing key written. Public key: {}", a[2]);
        }
        Some("manifest") if a.len() == 4 => {
            let exe = std::fs::read(&a[1]).unwrap_or_else(|e| die(&e.to_string()));
            if !exe.starts_with(b"MZ") {
                die("Not a Windows program.");
            }
            let m = format!(
                "{{\"product\":\"meeeh\",\"version\":\"{}\",\"file\":\"meeeh.exe\",\"size\":{},\"sha256\":\"{}\"}}\n",
                a[2].trim_start_matches('v'),
                exe.len(),
                crypto::hex(&crypto::sha256(&exe))
            );
            std::fs::write(&a[3], m).unwrap_or_else(|e| die(&e.to_string()));
            println!("Manifest written: {}", a[3]);
        }
        Some("sign") if a.len() == 3 => {
            let key = std::env::var("MEEEH_SIGNING_KEY").unwrap_or_else(|_| die("MEEEH_SIGNING_KEY is not set."));
            let mut private = hex_decode(&key);
            let data = std::fs::read(&a[1]).unwrap_or_else(|e| die(&e.to_string()));
            let sig = crypto::ecdsa_p256_sign(&private, &data).unwrap_or_else(|e| die(&e));
            util::zeroize(&mut private);
            std::fs::write(&a[2], crypto::hex(&sig)).unwrap_or_else(|e| die(&e.to_string()));
            println!("Signature written: {}", a[2]);
        }
        Some("verify") if a.len() == 4 => {
            let data = std::fs::read(&a[1]).unwrap_or_else(|e| die(&e.to_string()));
            let sig = hex_decode(&std::fs::read_to_string(&a[2]).unwrap_or_else(|e| die(&e.to_string())));
            let public = hex_decode(&std::fs::read_to_string(&a[3]).unwrap_or_else(|e| die(&e.to_string())));
            if crypto::ecdsa_p256_verify(&public, &data, &sig) {
                println!("Signature OK");
            } else {
                die("Signature INVALID");
            }
        }
        _ => die("usage: meeeh-release keygen <private> <public> | manifest <exe> <version> <out> | sign <file> <sig> | verify <file> <sig> <public>"),
    }
}
