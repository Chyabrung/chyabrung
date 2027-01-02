<script lang="rust">
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = writeText, catch)]
        fn write_text(text: &str) -> std::result::Result<Promise, JsValue>;

        type Promise;
        #[wasm_bindgen(method)]
        fn then(this: &Promise, done: &JsValue, failed: &JsValue);
    }

    find("main").on("click", |event| {
        let button = event.target().closest(".copy");
        if !button.exists() {
            return;
        }
        let code = button.closest(".code").find("code").text();
        let failed = || toast("Could not copy. Select the code and copy it yourself.");
        let Ok(copying) = write_text(code.trim_end()) else {
            return failed();
        };
        let done = move || {
            button.add_class("copied");
            button.set_attr("aria-label", "Copied");
            after(1600.milliseconds(), move || {
                button.remove_class("copied");
                button.set_attr("aria-label", "Copy code");
            });
        };
        copying.then(&Closure::once_into_js(done), &Closure::once_into_js(failed));
    });
</script>
