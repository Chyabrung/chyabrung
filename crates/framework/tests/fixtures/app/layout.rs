use chyabrung::ui::prelude::*;

pub fn layout(children: AnyView) -> impl IntoView {
    view! { <div id="root-layout">{children}</div> }
}
