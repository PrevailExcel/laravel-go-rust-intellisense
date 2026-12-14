use laravel::prelude::*;

use crate::http::handlers::posts;

pub fn routes(route: &mut Router) {
    route.get("/posts", posts::index);
    route.get("/posts/{post}", posts::show);
    route.prefix("/admin").group(|route| {
        route.get("/stats", posts::stats);
    });
    route.inertia("/about", "Abuot");
    route.view("/terms", "legal.terms");
}
