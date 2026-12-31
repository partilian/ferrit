//! Needs only Oracle Instant Client, no database:
//! `FERRIT_TEST_ORACLE_CLIENT=<folder> cargo test -p ferrit-oracle --test client`

use ferrit_driver::{Driver, Kind, Target};
use ferrit_oracle::Oracle;

/// One test, because the client is loaded once per process.
#[test]
fn loading_the_client() {
    let Ok(folder) = std::env::var("FERRIT_TEST_ORACLE_CLIENT") else {
        eprintln!("skipped: FERRIT_TEST_ORACLE_CLIENT is not set");
        return;
    };
    let connect = |client_folder: &str, target: &Target| {
        let started = std::time::Instant::now();
        let error = Oracle { client_folder: client_folder.into() }.connect(target, "nobody").err().expect("nothing listens there");
        let error = format!("{error:#}");
        println!("{:?} {error}", started.elapsed());
        error
    };
    // Nothing listens on port 1
    let target = Target { kind: Kind::Oracle, host: "127.0.0.1".into(), port: 1, database: "none".into(), user: "nobody".into(), ..Target::default() };
    let error = connect("C:/there is no such folder", &target);
    assert!(error.contains("Instant Client was not found"), "{error}");
    // A folder chosen later is used without a restart
    let error = connect(&folder, &target);
    assert!(error.contains("no answer from 127.0.0.1, port 1"), "{error}");
    let error = connect(&folder, &Target { host: "no-such-host.invalid".into(), ..target.clone() });
    assert!(error.contains("no address for the host"), "{error}");
    // The client itself speaks now. An unknown name takes it a minute, so give it an address
    let error = connect(&folder, &Target { host: String::new(), database: "//127.0.0.1:1/none".into(), ..target });
    assert!(error.contains("ORA-12541"), "{error}");
}
