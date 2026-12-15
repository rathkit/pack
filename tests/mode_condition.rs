//! A package's `production` and `development` exports follow the mode of the build, as in webpack and Vite.

use std::process::Command;

#[test]
fn the_mode_picks_the_export_condition() {
    let dir = std::env::temp_dir().join(format!("rkp-mode-condition-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("node_modules/flags");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(
        package.join("package.json"),
        r##"{"name":"flags","type":"module","exports":{".":{"development":"./dev.js","production":"./prod.js","default":"./any.js"},"./nested":{"import":{"production":"./prod.js","default":"./any.js"}}},"imports":{"#own":{"production":"./prod.js","default":"./any.js"}}}"##,
    )
    .unwrap();
    for (file, text) in [("dev.js", "export default 'dev';\n"), ("prod.js", "export default 'prod';\n"), ("any.js", "export default 'any';\n")] {
        std::fs::write(package.join(file), text).unwrap();
    }
    std::fs::write(package.join("own.js"), "export { default } from '#own';\n").unwrap();
    std::fs::write(dir.join("package.json"), "{\"type\":\"module\"}").unwrap();
    std::fs::write(dir.join("main.js"), "import a from 'flags';\nimport b from 'flags/nested';\nimport c from './node_modules/flags/own.js';\nconsole.log(a, b, c);\n").unwrap();
    for (arguments, expected) in [
        (&[][..], "prod prod prod\n"),
        (&["--platform=node"][..], "prod prod prod\n"),
        (&["--mode", "staging"][..], "prod prod prod\n"),
        (&["--mode", "development"][..], "dev any any\n"),
        (&["--condition", "development"][..], "dev any any\n"),
        (&["--mode", "development", "--condition", "production"][..], "prod prod prod\n"),
    ] {
        let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--no-config", "--outfile", "out.js"]).args(arguments).output().unwrap();
        assert!(run.status.success(), "{arguments:?}: {}", String::from_utf8_lossy(&run.stderr));
        let out = Command::new("node").current_dir(&dir).arg("out.js").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{arguments:?}");
    }
    // A config file that names one of them is not given the other.
    std::fs::write(dir.join("webpack.config.js"), "export default { resolve: { conditionNames: ['development', 'import'] } };\n").unwrap();
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(&dir).args(["bundle", "main.js", "--format=esm", "--outfile", "out.js", "--config", "webpack.config.js"]).output().unwrap();
    assert!(run.status.success(), "config: {}", String::from_utf8_lossy(&run.stderr));
    let out = Command::new("node").current_dir(&dir).arg("out.js").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "dev any any\n", "config");
    let _ = std::fs::remove_dir_all(&dir);
}
