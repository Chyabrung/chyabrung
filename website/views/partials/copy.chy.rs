<script lang="rust">
    use wasm_bindgen::prelude::*;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(js_namespace = ["navigator", "clipboard"], js_name = writeText, catch)]
        fn write_text(text: &str) -> std::result::Result<JsValue, JsValue>;
    }

    find("main").on("click", |event| {
        let button = event.target().closest(".copy");
        if !button.exists() {
            return;
        }
        let code = button.closest(".code").find("code").text();
        if write_text(code.trim_end()).is_err() {
            return toast("Could not copy. Select the code and copy it yourself.");
        }
        button.add_class("copied");
        button.set_attr("aria-label", "Copied");
        after(1600.milliseconds(), move || {
            button.remove_class("copied");
            button.set_attr("aria-label", "Copy code");
        });
    });
</script>
