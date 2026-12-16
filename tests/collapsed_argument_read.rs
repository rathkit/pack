//! The argument of a call that is written as its value is still read by what stood for the parameter.

use rathkit_pack::minify::{Options, minify, verify};

fn small(source: &str) -> String {
    let options = Options { whitespace: true, identifiers: true, syntax: true, ..Options::default() };
    verify(source, &options).unwrap_or_else(|e| panic!("{source}: {e}"));
    minify(source, &options).unwrap().trim_end().to_string()
}

#[test]
fn a_name_that_only_collapsed_calls_read_stays_declared() {
    // `options` stands for `rendererOptions` where `createRenderer(rendererOptions)` is written as `baseCreateRenderer(rendererOptions)`: the
    // declaration of `rendererOptions` is still needed, however many of the calls were written that way.
    let source = r#"function createRenderer(options) {
	return baseCreateRenderer(options);
}
function createHydrationRenderer(options) {
	return baseCreateRenderer(options, createHydrationFunctions);
}
const nodeOps = {
	insert: (child, parent, anchor) => {
		parent.insertBefore(child, anchor || null);
	},
	remove: (child) => {
		const parent = child.parentNode;
		if (parent) {
			parent.removeChild(child);
		}
	}
};
const patchProp = (el, key, prevValue, nextValue) => {
	if (key === "class") {
		patchClass(el, nextValue);
	} else {
		patchAttr(el, key, nextValue);
	}
};
const rendererOptions = /* @__PURE__ */ extend({ patchProp }, nodeOps);
function ensureRenderer() {
	return renderer || (renderer = createRenderer(rendererOptions));
}
function ensureHydrationRenderer() {
	renderer = enabledHydration ? renderer : createHydrationRenderer(rendererOptions);
	enabledHydration = true;
	return renderer;
}
"#;
    let out = small(source);
    assert!(out.contains("extend("), "{out}");
}
