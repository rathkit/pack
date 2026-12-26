use super::*;

fn resolver(fs: MemFs) -> Resolver {
    Resolver::with_fs(Box::new(fs), ResolveOptions::default())
}

fn resolve(r: &Resolver, from: &str, spec: &str) -> Result<String, ResolveError> {
    r.resolve(Path::new(from), spec, ResolveKind::Import).map(|r| r.path.to_string_lossy().into_owned())
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn relative_files_and_extensions() {
    let r = resolver(MemFs::new().with("/p/a.js", "").with("/p/b/index.js", "").with("/p/c.json", "{}").with("/p/d.x.js", ""));
    assert_eq!(resolve(&r, "/p", "./a").unwrap(), "/p/a.js");
    assert_eq!(resolve(&r, "/p", "./a.js").unwrap(), "/p/a.js");
    assert_eq!(resolve(&r, "/p", "./b").unwrap(), "/p/b/index.js");
    assert_eq!(resolve(&r, "/p", "./b/").unwrap(), "/p/b/index.js");
    assert_eq!(resolve(&r, "/p/b", "..").unwrap_err(), ResolveError::NotFound { specifier: "..".into(), from: "/p/b".into() });
    assert_eq!(resolve(&r, "/p/b", "../c").unwrap(), "/p/c.json");
    assert_eq!(resolve(&r, "/p", "./d.x").unwrap(), "/p/d.x.js");
    assert_eq!(resolve(&r, "/p", "/p/a").unwrap(), "/p/a.js");
    assert!(matches!(resolve(&r, "/p", "./missing"), Err(ResolveError::NotFound { .. })));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn a_file_wins_over_a_directory_of_the_same_name() {
    let r = resolver(MemFs::new().with("/p/a.js", "").with("/p/a/index.js", ""));
    assert_eq!(resolve(&r, "/p", "./a").unwrap(), "/p/a.js");
    assert_eq!(resolve(&r, "/p", "./a/").unwrap(), "/p/a/index.js");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn directory_entry_from_main_fields() {
    let r = resolver(
        MemFs::new()
            .with("/p/lib/package.json", r#"{"main": "./cjs.js", "module": "esm"}"#)
            .with("/p/lib/cjs.js", "")
            .with("/p/lib/esm/index.js", ""),
    );
    assert_eq!(resolve(&r, "/p", "./lib").unwrap(), "/p/lib/esm/index.js", "module is tried before main");
    let r = resolver(MemFs::new().with("/p/lib/package.json", r#"{"main": "missing.js"}"#).with("/p/lib/index.js", ""));
    assert_eq!(resolve(&r, "/p", "./lib").unwrap(), "/p/lib/index.js", "an unusable main falls back to index");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn bare_specifiers_walk_up_node_modules() {
    let r = resolver(
        MemFs::new()
            .with("/p/node_modules/dep/package.json", r#"{"main": "main.js"}"#)
            .with("/p/node_modules/dep/main.js", "")
            .with("/p/node_modules/dep/sub/x.js", "")
            .with("/p/node_modules/@s/pkg/index.js", "")
            .with("/p/src/deep/node_modules/dep/index.js", ""),
    );
    assert_eq!(resolve(&r, "/p/src", "dep").unwrap(), "/p/node_modules/dep/main.js");
    assert_eq!(resolve(&r, "/p/src", "dep/sub/x").unwrap(), "/p/node_modules/dep/sub/x.js");
    assert_eq!(resolve(&r, "/p/src", "@s/pkg").unwrap(), "/p/node_modules/@s/pkg/index.js");
    assert_eq!(resolve(&r, "/p/src/deep", "dep").unwrap(), "/p/src/deep/node_modules/dep/index.js", "the nearest wins");
    assert!(matches!(resolve(&r, "/p/src", "nope"), Err(ResolveError::NotFound { .. })));
    assert!(matches!(resolve(&r, "/p/src", "@s"), Err(ResolveError::InvalidSpecifier { .. })));
}

fn exports_fs(exports: &str) -> Resolver {
    resolver(
        MemFs::new()
            .with("/p/node_modules/pkg/package.json", &format!(r#"{{"name": "pkg", "exports": {exports}}}"#))
            .with("/p/node_modules/pkg/index.js", "")
            .with("/p/node_modules/pkg/esm.mjs", "")
            .with("/p/node_modules/pkg/cjs.cjs", "")
            .with("/p/node_modules/pkg/lib/a.js", "")
            .with("/p/node_modules/pkg/lib/b.js", "")
            .with("/p/node_modules/pkg/internal/secret.js", ""),
    )
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn exports_string_and_conditions() {
    let r = exports_fs(r#""./index.js""#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/index.js");
    assert!(matches!(resolve(&r, "/p", "pkg/lib/a"), Err(ResolveError::NotExported { .. })));

    let r = exports_fs(r#"{"import": "./esm.mjs", "require": "./cjs.cjs", "default": "./index.js"}"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/esm.mjs");
    let required = r.resolve(Path::new("/p"), "pkg", ResolveKind::Require).unwrap();
    assert_eq!(required.path, Path::new("/p/node_modules/pkg/cjs.cjs"));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn condition_order_is_the_file_order() {
    let r = exports_fs(r#"{"default": "./index.js", "import": "./esm.mjs"}"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/index.js", "default came first");
    let r = exports_fs(r#"{"module": "./esm.mjs", "default": "./index.js"}"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/esm.mjs", "module is a configured condition");
    let r = exports_fs(r#"{"browser": "./esm.mjs", "default": "./index.js"}"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/index.js", "browser is not configured");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn nested_conditions_and_arrays() {
    let r = exports_fs(r#"{"node": {"import": "./esm.mjs"}, "import": {"types": "./nope.d.ts", "default": "./index.js"}}"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/index.js", "an unmatched inner condition falls through");
    let r = exports_fs(r#"["./missing-condition-not-checked.js", "./index.js"]"#);
    assert_eq!(resolve(&r, "/p", "pkg").unwrap(), "/p/node_modules/pkg/missing-condition-not-checked.js", "arrays take the first valid target without checking it exists");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn subpaths_patterns_and_null() {
    let r = exports_fs(r#"{".": "./index.js", "./lib/*": "./lib/*.js", "./lib/b": null, "./internal/*": null, "./feature": {"import": "./esm.mjs"}}"#);
    assert_eq!(resolve(&r, "/p", "pkg/lib/a").unwrap(), "/p/node_modules/pkg/lib/a.js");
    assert_eq!(resolve(&r, "/p", "pkg/feature").unwrap(), "/p/node_modules/pkg/esm.mjs");
    assert!(matches!(resolve(&r, "/p", "pkg/lib/b"), Err(ResolveError::NotExported { .. })), "an exact null beats the pattern");
    assert!(matches!(resolve(&r, "/p", "pkg/internal/secret"), Err(ResolveError::NotExported { .. })));
    assert!(matches!(resolve(&r, "/p", "pkg/unlisted"), Err(ResolveError::NotExported { .. })));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn the_longest_pattern_prefix_wins() {
    let r = exports_fs(r#"{"./*": "./index.js", "./lib/*": "./lib/*.js"}"#);
    assert_eq!(resolve(&r, "/p", "pkg/lib/a").unwrap(), "/p/node_modules/pkg/lib/a.js");
    assert_eq!(resolve(&r, "/p", "pkg/other").unwrap(), "/p/node_modules/pkg/index.js");
}

#[test]
fn targets_cannot_escape_the_package() {
    let r = exports_fs(r#"{".": "../outside.js"}"#);
    assert!(matches!(resolve(&r, "/p", "pkg"), Err(ResolveError::InvalidTarget { .. })));
    let r = exports_fs(r#"{"./*": "./lib/*.js"}"#);
    assert!(matches!(resolve(&r, "/p", "pkg/../secret"), Err(ResolveError::InvalidTarget { .. }) | Err(ResolveError::NotExported { .. })));
    let r = exports_fs(r#"{".": "./node_modules/x.js"}"#);
    assert!(matches!(resolve(&r, "/p", "pkg"), Err(ResolveError::InvalidTarget { .. })));
}

#[test]
fn exports_hide_files_even_when_they_exist() {
    let r = exports_fs(r#"{".": "./index.js"}"#);
    assert!(matches!(resolve(&r, "/p", "pkg/internal/secret.js"), Err(ResolveError::NotExported { .. })));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn package_imports() {
    let r = resolver(
        MemFs::new()
            .with("/p/package.json", r##"{"name": "app", "imports": {"#util": "./src/util.js", "#dep": "dep", "#c/*": {"import": "./src/c/*.js"}}}"##)
            .with("/p/src/util.js", "")
            .with("/p/src/c/x.js", "")
            .with("/p/src/main.js", "")
            .with("/p/node_modules/dep/index.js", ""),
    );
    assert_eq!(resolve(&r, "/p/src", "#util").unwrap(), "/p/src/util.js");
    assert_eq!(resolve(&r, "/p/src", "#dep").unwrap(), "/p/node_modules/dep/index.js");
    assert_eq!(resolve(&r, "/p/src", "#c/x").unwrap(), "/p/src/c/x.js");
    assert!(matches!(resolve(&r, "/p/src", "#nope"), Err(ResolveError::ImportNotDefined { .. })));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn a_package_can_import_itself() {
    let r = resolver(
        MemFs::new()
            .with("/p/package.json", r#"{"name": "me", "exports": {".": "./index.js", "./x": "./x.js"}}"#)
            .with("/p/index.js", "")
            .with("/p/x.js", "")
            .with("/p/src/a.js", ""),
    );
    assert_eq!(resolve(&r, "/p/src", "me/x").unwrap(), "/p/x.js");
}

#[test]
fn package_metadata() {
    let r = resolver(
        MemFs::new()
            .with("/p/node_modules/lib/package.json", r#"{"name": "lib", "version": "1.2.3", "type": "module", "sideEffects": ["./polyfill.js", "*.css", "src/**/*.side.js"]}"#)
            .with("/p/node_modules/lib/index.js", "")
            .with("/p/node_modules/lib/polyfill.js", "")
            .with("/p/node_modules/lib/src/deep/a.side.js", ""),
    );
    let found = r.resolve(Path::new("/p"), "lib", ResolveKind::Import).unwrap();
    let package = found.package.unwrap();
    assert_eq!((package.name.as_deref(), package.version.as_deref(), package.is_module), (Some("lib"), Some("1.2.3"), true));
    assert!(!package.file_has_side_effects(Path::new("/p/node_modules/lib/index.js")));
    assert!(package.file_has_side_effects(Path::new("/p/node_modules/lib/polyfill.js")));
    assert!(package.file_has_side_effects(Path::new("/p/node_modules/lib/src/deep/a.side.js")));
    assert!(package.file_has_side_effects(Path::new("/p/node_modules/lib/styles/site.css")));
}

#[test]
fn side_effects_flag_values() {
    let none = Package::from_json(Path::new("/x"), Json::parse(r#"{"sideEffects": false}"#).unwrap());
    assert!(!none.file_has_side_effects(Path::new("/x/a.js")));
    let all = Package::from_json(Path::new("/x"), Json::parse(r#"{"sideEffects": true}"#).unwrap());
    assert!(all.file_has_side_effects(Path::new("/x/a.js")));
    let absent = Package::from_json(Path::new("/x"), Json::parse("{}").unwrap());
    assert!(absent.file_has_side_effects(Path::new("/x/a.js")));
}

#[test]
fn broken_package_json_is_reported() {
    let r = resolver(MemFs::new().with("/p/node_modules/bad/package.json", "{oops").with("/p/node_modules/bad/index.js", ""));
    assert!(matches!(resolve(&r, "/p", "bad"), Err(ResolveError::BadPackageJson { .. })));
}

#[test]
fn glob_matching() {
    for (pattern, path, expect) in [
        ("*.css", "a/b/c.css", true),
        ("*.css", "a/b/c.js", false),
        ("src/*.js", "src/a.js", true),
        ("src/*.js", "src/x/a.js", false),
        ("src/**/*.js", "src/x/y/a.js", true),
        ("src/**/*.js", "src/a.js", true),
        ("polyfill.js", "deep/polyfill.js", true),
        ("a/polyfill.js", "deep/a/polyfill.js", false),
        ("*.{css,less}", "x.less", true),
        ("*.{css,less}", "x.scss", false),
        ("fil?.js", "file.js", true),
    ] {
        assert_eq!(glob_matches(pattern, path), expect, "{pattern} vs {path}");
    }
}

#[test]
fn normalize_paths() {
    assert_eq!(normalize(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    assert_eq!(normalize(Path::new("/../a")), Path::new("/a"));
    assert_eq!(normalize(Path::new("../../a/../b")), Path::new("../../b"));
    assert_eq!(normalize(Path::new("a/..")), Path::new(""));
}

#[test]
fn a_package_json_that_does_not_parse_does_not_block_resolution() {
    let r = resolver(MemFs::new().with("/p/tmpl/package.json", "{ <%= name %> }").with("/p/tmpl/a.js", "").with("/p/node_modules/dep/index.js", ""));
    let found = r.resolve(Path::new("/p/tmpl"), "./a", ResolveKind::Import).unwrap();
    assert!(found.package.is_none());
    assert_eq!(r.resolve(Path::new("/p/tmpl"), "dep", ResolveKind::Import).unwrap().path, Path::new("/p/node_modules/dep/index.js"));
    assert!(matches!(r.package_for(Path::new("/p/tmpl/a.js")), Err(ResolveError::BadPackageJson { .. })), "the problem is still reported to those who ask");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn aliases_and_base_url() {
    let fs = MemFs::new()
        .with("/p/src/lib/util.ts", "")
        .with("/p/src/components/button/index.tsx", "")
        .with("/p/shared/a.js", "")
        .with("/p/node_modules/real/index.js", "")
        .with("/p/node_modules/other/index.js", "");
    let options = ResolveOptions {
        alias: vec![
            Alias { pattern: "@/*".into(), replacements: vec!["/p/src/*".into()], exact_only: true },
            Alias { pattern: "shared".into(), replacements: vec!["/p/shared".into()], exact_only: false },
            Alias { pattern: "fake".into(), replacements: vec!["real".into()], exact_only: true },
            Alias { pattern: "multi/*".into(), replacements: vec!["/p/missing/*".into(), "/p/src/lib/*".into()], exact_only: true },
        ],
        base_url: Some(PathBuf::from("/p/src")),
        ..ResolveOptions::default()
    };
    let r = Resolver::with_fs(Box::new(fs), options);
    assert_eq!(resolve(&r, "/p/x", "@/lib/util").unwrap(), "/p/src/lib/util.ts");
    assert_eq!(resolve(&r, "/p/x", "@/components/button").unwrap(), "/p/src/components/button/index.tsx");
    assert_eq!(resolve(&r, "/p/x", "shared/a").unwrap(), "/p/shared/a.js", "a plain alias also covers what is below it");
    assert_eq!(resolve(&r, "/p/x", "fake").unwrap(), "/p/node_modules/real/index.js", "an alias may name a package");
    assert_eq!(resolve(&r, "/p/x", "multi/util").unwrap(), "/p/src/lib/util.ts", "the next replacement is tried when one misses");
    assert_eq!(resolve(&r, "/p/x", "lib/util").unwrap(), "/p/src/lib/util.ts", "baseUrl");
    assert_eq!(resolve(&r, "/p/x", "other").unwrap(), "/p/node_modules/other/index.js", "packages still resolve");
    assert!(matches!(resolve(&r, "/p/x", "@/missing"), Err(ResolveError::NotFound { .. })));
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn a_file_under_base_url_does_not_hide_a_package_from_other_packages() {
    let fs = || {
        MemFs::new()
            .with("/p/mobx.jsx", "")
            .with("/p/local.js", "")
            .with("/p/node_modules/mobx/index.js", "")
            .with("/p/node_modules/tree/index.js", "")
    };
    let options = ResolveOptions { base_url: Some(PathBuf::from("/p")), ..ResolveOptions::default() };
    let r = Resolver::with_fs(Box::new(fs()), options.clone());
    assert_eq!(resolve(&r, "/p/node_modules/tree", "mobx").unwrap(), "/p/node_modules/mobx/index.js", "a package means the package");
    assert_eq!(resolve(&r, "/p/node_modules/tree", "local").unwrap(), "/p/local.js", "baseUrl is still tried after the packages");
    assert_eq!(resolve(&r, "/p/x", "mobx").unwrap(), "/p/mobx.jsx", "the project's own files: baseUrl first, as TypeScript has it");
    // Vite does not read baseUrl: its projects mean the package.
    let r = Resolver::with_fs(Box::new(fs()), ResolveOptions { base_url_last: true, ..options });
    assert_eq!(resolve(&r, "/p/x", "mobx").unwrap(), "/p/node_modules/mobx/index.js");
    assert_eq!(resolve(&r, "/p/x", "local").unwrap(), "/p/local.js");
}

#[test]
#[cfg(unix)] // in-memory files at /p/...: not absolute paths on Windows
fn typescript_extension_aliases() {
    let r = resolver(MemFs::new().with("/p/a.ts", "").with("/p/b.tsx", "").with("/p/c.js", "").with("/p/c.ts", "").with("/p/d.mts", ""));
    assert_eq!(resolve(&r, "/p", "./a.js").unwrap(), "/p/a.ts", "a.js that does not exist is a.ts");
    assert_eq!(resolve(&r, "/p", "./b.js").unwrap(), "/p/b.tsx");
    assert_eq!(resolve(&r, "/p", "./c.js").unwrap(), "/p/c.js", "a file that exists wins");
    assert_eq!(resolve(&r, "/p", "./d.mjs").unwrap(), "/p/d.mts");
    assert_eq!(resolve(&r, "/p", "./a").unwrap(), "/p/a.ts");
}

#[test]
fn the_verbatim_prefix_of_a_windows_path_is_dropped() {
    assert_eq!(without_verbatim_prefix(Path::new(r"\\?\C:\dir\file.js")), Path::new(r"C:\dir\file.js"));
    // Only a drive path has a plain form: a network path and an ordinary path stay as they are.
    assert_eq!(without_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.js")), Path::new(r"\\?\UNC\server\share\a.js"));
    assert_eq!(without_verbatim_prefix(Path::new("/p/a.js")), Path::new("/p/a.js"));
}

#[cfg(unix)]
#[test]
fn real_paths_through_linked_folders_and_linked_files() {
    // `link` is a folder that points at `real`; `real/b.js` is a file that points at `real/a.js`.
    let root = std::env::temp_dir().join(format!("rk-real-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("real")).unwrap();
    std::fs::write(root.join("real/a.js"), "").unwrap();
    std::fs::write(root.join("real/c.js"), "").unwrap();
    std::os::unix::fs::symlink(root.join("real"), root.join("link")).unwrap();
    std::os::unix::fs::symlink(root.join("real/a.js"), root.join("real/b.js")).unwrap();
    let real = std::fs::canonicalize(&root).unwrap().join("real");
    let r = Resolver::new(ResolveOptions::default());
    let found = |from: &Path, spec: &str| r.resolve(from, spec, ResolveKind::Import).unwrap().path;
    // A file in a linked folder (twice: the second answer comes from what was learned about the folder).
    assert_eq!(found(&root, "./link/a.js"), real.join("a.js"));
    assert_eq!(found(&root, "./link/c.js"), real.join("c.js"));
    // A linked file is the file it points at, wherever the link is met.
    assert_eq!(found(&root, "./real/b.js"), real.join("a.js"));
    assert_eq!(found(&root, "./link/b.js"), real.join("a.js"));
    let _ = std::fs::remove_dir_all(&root);
}

/// A folder that is asked about again and again is read once; the answers must be the ones the file system gives one by one: files, folders,
/// links to either, names that are not there, and a name with a slash after it.
#[cfg(target_os = "linux")]
#[test]
fn a_listed_folder_answers_as_the_file_system_does() {
    let root = std::env::temp_dir().join(format!("rk-listed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("sub")).unwrap();
    for i in 0..20 {
        std::fs::write(root.join(format!("f{i}.js")), "").unwrap();
    }
    std::os::unix::fs::symlink(root.join("f1.js"), root.join("link_file")).unwrap();
    std::os::unix::fs::symlink(root.join("sub"), root.join("link_dir")).unwrap();
    std::os::unix::fs::symlink(root.join("nothing"), root.join("broken")).unwrap();
    let fs = RealFs::new();
    let names: Vec<String> = (0..24).map(|i| format!("f{i}.js")).chain(["sub", "link_file", "link_dir", "broken", "absent", "sub/", "f2.js/"].map(String::from)).collect();
    // Twice: the first answers come from the file system, the later ones from the listing.
    for _ in 0..3 {
        for name in &names {
            let path = root.join(name);
            assert_eq!(fs.is_file(&path), path.is_file(), "is_file {name}");
            assert_eq!(fs.is_dir(&path), path.is_dir(), "is_dir {name}");
            assert_eq!(fs.may_be_link(&path), std::fs::symlink_metadata(&path).map_or(true, |m| m.file_type().is_symlink()), "may_be_link {name}");
        }
    }
    let _ = std::fs::remove_dir_all(&root);
}

/// A real path made from the folders' real paths is the one the system gives, whatever the links are, and a missing one is missing.
#[cfg(target_os = "linux")]
#[test]
fn real_paths_are_those_of_the_system() {
    let dir = std::env::temp_dir().join(format!("rk-real-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a/b/c")).unwrap();
    std::fs::create_dir_all(dir.join("store/pkg/dist")).unwrap();
    for file in ["a/b/c/file.js", "store/pkg/dist/index.js", "store/pkg/package.json"] {
        std::fs::write(dir.join(file), "{}").unwrap();
    }
    let link = |target: &str, at: &str| std::os::unix::fs::symlink(target, dir.join(at)).unwrap();
    link("../../store/pkg", "a/b/pkg");
    link("b", "a/alias");
    link(&dir.join("a/b/c").to_string_lossy(), "whole");
    link("alias/pkg/dist", "a/chain");
    link("chain/../../other", "a/above");
    link("alias/pkg/../../a", "a/through");
    link("loop2", "loop1");
    link("loop1", "loop2");
    link("nowhere", "dangling");
    link("dist/index.js", "store/pkg/main.js");
    let fs = RealFs::new();
    let paths = [
        "a/b/c/file.js", "a/b/pkg/dist/index.js", "a/alias/pkg/package.json", "whole/file.js", "a/chain/index.js", "a/above", "a/through", "loop1", "loop1/x", "dangling",
        "a/b/pkg/main.js", "a/b/none", "a/b/c/file.js/x", "a/b/pkg", ".",
    ];
    for round in 0..2 {
        for path in paths {
            let path = dir.join(path);
            assert_eq!(fs.canonicalize(&path).ok(), std::fs::canonicalize(&path).ok(), "{} in round {round}", path.display());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Two files of a folder ask for the same packages, by `import` and by `require`.
#[test]
#[cfg(unix)] // in-memory files at /app/...: not absolute paths on Windows
fn a_name_is_looked_up_once_for_each_folder_and_kind() {
    let fs = MemFs::new()
        .with("/app/node_modules/both/package.json", r#"{ "exports": { "import": "./i.js", "require": "./r.js" } }"#)
        .with("/app/node_modules/both/i.js", "")
        .with("/app/node_modules/both/r.js", "")
        .with("/app/lib/node_modules/both/index.js", "")
        .with("/app/src/a.js", "");
    let resolver = Resolver::with_fs(Box::new(fs), ResolveOptions::default());
    for _ in 0..2 {
        let find = |from: &str, kind| resolver.resolve(Path::new(from), "both", kind).unwrap().path;
        assert_eq!(find("/app/src", ResolveKind::Import), Path::new("/app/node_modules/both/i.js"));
        assert_eq!(find("/app/src", ResolveKind::Require), Path::new("/app/node_modules/both/r.js"));
        assert_eq!(find("/app/lib", ResolveKind::Import), Path::new("/app/lib/node_modules/both/index.js"));
        assert!(resolver.resolve(Path::new("/app/src"), "neither", ResolveKind::Import).is_err());
    }
    assert_eq!(resolver.memo.named.lock().unwrap().len(), 3);
}

/// pnpm links one package into the `node_modules` of every package that asks for it.
#[cfg(unix)]
#[test]
fn a_package_linked_from_two_places_is_read_once() {
    let root = std::env::temp_dir().join(format!("rk-linked-package-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("store")).unwrap();
    std::fs::write(root.join("store/package.json"), r#"{ "name": "shared", "version": "1.2.3", "type": "module", "sideEffects": ["./a.js"] }"#).unwrap();
    let places = ["one", "two"].map(|name| root.join(name));
    for place in &places {
        std::os::unix::fs::symlink(root.join("store"), place).unwrap();
    }
    let r = Resolver::new(ResolveOptions::default());
    let [one, two] = places.each_ref().map(|place| r.read_package(place).unwrap().expect("a package"));
    assert!(Arc::ptr_eq(&one.json, &two.json), "its text was parsed twice");
    for (package, place) in [(&one, &places[0]), (&two, &places[1])] {
        assert_eq!(&package.dir, place, "it is told by the path that was asked for");
        assert_eq!((package.name.as_deref(), package.is_module), (Some("shared"), true));
        assert!(package.file_has_side_effects(&place.join("a.js")) && !package.file_has_side_effects(&place.join("b.js")));
    }
    let _ = std::fs::remove_dir_all(&root);
}
