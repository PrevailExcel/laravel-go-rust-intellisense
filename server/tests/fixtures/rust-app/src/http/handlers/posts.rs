use laravel::inertia::{self, Page, props};
use laravel::view::View;

pub async fn index() -> Page {
    inertia::render("Posts/Index", props! {})
}

pub async fn show() -> Page {
    inertia::render("Posts/Shwo", props! {})
}

pub async fn stats() -> View {
    view("posts.stats", ())
}

#[laravel::input]
pub struct StorePost {
    #[validate(required, unique("posts", "slug"))]
    slug: String,
    #[validate(required, exists("categorys", "id"))]
    category_id: i64,
}
