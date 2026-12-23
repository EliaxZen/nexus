use super::*;
use std::net::TcpListener;

const KEY: &str = include_str!("../tests/data/teste.pub");
const FILE: &[u8] = include_bytes!("../tests/data/pacote.bin");
const SIG: &str = include_str!("../tests/data/pacote.bin.minisig");

fn serve(body: Vec<u8>) -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/x", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut b = [0; 2048];
            _ = s.read(&mut b);
            _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes());
            _ = s.write_all(&body);
        }
    });
    url
}
fn update(url: String) -> Update {
    Update { version: "9.0.0".into(), notes: String::new(), asset: Asset { url, signature: SIG.into() } }
}

#[test]
fn compara_versoes_por_numero() {
    assert!(newer("v0.10.0", "0.9.9"));
    assert!(newer("1.0.0", "0.99.99"));
    for (a, b) in [("0.1.0", "0.1.0"), ("0.1.0", "0.2.0"), ("../../x", "0.1.0"), ("1.0", "0.1.0"), ("1.0.0.0", "0.1.0")] {
        assert!(!newer(a, b), "{a} {b}");
    }
}
#[test]
fn acha_versao_nova_no_manifesto() {
    let j = |v: &str| serve(format!(r#"{{"version":"{v}","notes":"oi","platforms":{{"windows":{{"url":"u","signature":"s"}}}}}}"#).into_bytes());
    assert_eq!(check_at(&j("99.0.0")).unwrap().unwrap().notes, "oi");
    assert!(check_at(&j(crate::VERSION)).unwrap().is_none());
}
#[test]
fn instala_so_o_que_confere_com_a_assinatura() {
    let d = std::env::temp_dir().join(format!("nexus-up-{}", rand::random::<u64>()));
    let mut last = 0.0;
    let p = update(serve(FILE.to_vec())).download_with(KEY, &d, |x| last = x).unwrap();
    assert_eq!((std::fs::read(&p).unwrap(), last), (FILE.to_vec(), 1.0));
    std::fs::remove_file(p).unwrap();

    let mut bad = FILE.to_vec();
    bad[10] ^= 1;
    assert!(update(serve(bad)).download_with(KEY, &d, |_| ()).is_err());
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "nada pode sobrar no disco");
    std::fs::remove_dir_all(d).ok();
}
