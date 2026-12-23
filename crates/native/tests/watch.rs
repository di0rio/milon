//! Watches a real project. Needs `npm ci` in `fixtures`.

use std::{fs, path::Path, time::Duration};

use milon_native::{Handle, Output};
use milon_protocol::{Command, Event, Outcome};

async fn outcome(engine: &mut Handle) -> Outcome {
    let finished = async {
        loop {
            match engine.outputs.recv().await.expect("the engine is alive") {
                Output::Event(Event::RunFinished { outcome, .. }) => return outcome,
                Output::Unsupported(reason) => panic!("{reason}"),
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), finished)
        .await
        .expect("the change starts a run")
}

/// Nothing imports the new file by name, so only the glob connects it to the test.
#[tokio::test]
async fn a_new_file_runs_the_tests_whose_glob_lists_it() {
    struct Page<'a>(&'a Path);
    impl Drop for Page<'_> {
        fn drop(&mut self) {
            let _ = fs::remove_file(self.0);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/watch");
    let path = root.join("pages/two.ts");
    let page = Page(&path);
    let _ = fs::remove_file(&path);

    let mut engine = milon_native::start(&root, true);
    let run = Command::Run {
        files: vec![],
        filters: vec![],
        name_pattern: None,
        update: false,
    };
    engine.commands.send(run).unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
    fs::write(&path, "export default 2\n").unwrap();
    assert_eq!(outcome(&mut engine).await, Outcome::Failed);
    drop(page);
    assert_eq!(outcome(&mut engine).await, Outcome::Passed);
}
