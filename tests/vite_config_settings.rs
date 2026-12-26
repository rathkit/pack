//! What a Vite config says about JSX, and what `baseUrl` of a tsconfig.json means beside one.

use std::path::{Path, PathBuf};
use std::process::Command;

fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rkp-vite-settings-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (path, text) in files {
        let at = dir.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    dir
}

/// What the bundle of `main.jsx` prints.
fn printed(dir: &Path, arguments: &[&str]) -> String {
    let run = Command::new(env!("CARGO_BIN_EXE_rkp")).current_dir(dir).args(["bundle", "main.jsx", "--format=esm", "--outfile", "out.mjs"]).args(arguments).output().unwrap();
    assert!(run.status.success(), "{arguments:?}: {}", String::from_utf8_lossy(&run.stderr));
    let out = Command::new("node").current_dir(dir).arg("out.mjs").output().unwrap();
    assert!(out.status.success(), "{arguments:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

const RUNTIME: &str = "export const jsx = (t) => 'automatic ' + t;\nexport const jsxs = jsx;\nexport const Fragment = 'f';\n";

#[test]
fn the_jsx_settings_of_a_vite_config_win_over_the_tsconfig() {
    let dir = project(
        "jsx",
        &[
            ("package.json", "{\"type\":\"module\"}"),
            ("tsconfig.json", "{\"compilerOptions\":{\"jsx\":\"react\",\"jsxFactory\":\"globalThis.h\"}}"),
            ("node_modules/ui/package.json", "{\"name\":\"ui\",\"type\":\"module\"}"),
            ("node_modules/ui/jsx-runtime.js", RUNTIME),
            ("main.jsx", "globalThis.h = (t) => 'classic ' + t;\nglobalThis.own = (t) => 'own ' + t;\nconsole.log(<b />);\n"),
            ("vite.config.js", "export default { esbuild: { jsx: 'automatic', jsxImportSource: 'ui' } };\n"),
            ("oxc/vite.config.js", "export default { oxc: { jsx: { runtime: 'automatic', importSource: 'ui' } } };\n"),
            ("factory/vite.config.js", "export default { esbuild: { jsxFactory: 'globalThis.own' } };\n"),
            ("plain/vite.config.js", "export default { esbuild: false };\n"),
        ],
    );
    assert_eq!(printed(&dir, &["--config", "vite.config.js"]), "automatic b");
    assert_eq!(printed(&dir, &["--config", "oxc/vite.config.js"]), "automatic b");
    assert_eq!(printed(&dir, &["--config", "factory/vite.config.js"]), "own b");
    assert_eq!(printed(&dir, &["--config", "plain/vite.config.js"]), "classic b", "nothing said: tsconfig.json");
    // Without a tsconfig.json a factory alone means the classic form.
    std::fs::remove_file(dir.join("tsconfig.json")).unwrap();
    assert_eq!(printed(&dir, &["--config", "factory/vite.config.js"]), "own b");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_installed_package_wins_over_base_url_beside_a_vite_config() {
    let dir = project(
        "base-url",
        &[
            ("package.json", "{\"type\":\"module\"}"),
            ("tsconfig.json", "{\"compilerOptions\":{\"baseUrl\":\".\"}}"),
            ("node_modules/store/package.json", "{\"name\":\"store\",\"type\":\"module\",\"main\":\"index.js\"}"),
            ("node_modules/store/index.js", "export default 'package';\n"),
            ("store.js", "export default 'project';\n"),
            ("lib/only.js", "export default 'only';\n"),
            ("main.jsx", "import a from 'store';\nimport b from 'lib/only';\nconsole.log(a, b);\n"),
            ("vite.config.js", "export default {};\n"),
            ("paths/vite.config.js", "export default { resolve: { tsconfigPaths: true } };\n"),
        ],
    );
    assert_eq!(printed(&dir, &["--config", "vite.config.js"]), "package only");
    assert_eq!(printed(&dir, &["--config", "paths/vite.config.js"]), "project only");
    assert_eq!(printed(&dir, &["--no-config"]), "project only", "baseUrl first, as TypeScript has it");
    let _ = std::fs::remove_dir_all(&dir);
}
