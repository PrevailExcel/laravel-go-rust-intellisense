package posts

import (
	"go.laravel.com/config"
	"go.laravel.com/inertia"
	"go.laravel.com/urls"
	"go.laravel.com/validation/rule"
	"go.laravel.com/web"
)

func Index(r *web.Request) *web.Response {
	return inertia.Render("Posts/Index")
}

func Show(r *web.Request) *web.Response {
	link, _ := urls.Route(r, "posts.show", "post", 1)
	_, _ = urls.Route(r, "posts.shwo", "post", 1)
	_, _ = urls.Route(r, "posts.show", "id", 1)
	_ = r.RouteIs("admin.*")
	_ = r.RouteIs("billing.*")
	_ = link
	return inertia.Render("Posts/Shwo")
}

func Store(r *web.Request) *web.Response {
	_ = rule.Unique("posts", "slug")
	_ = rule.Exists("post", "id")
	_ = rule.Unique("posts", "title")
	return web.RedirectRoute("admin.stats")
}

func Stats(r *web.Request) *web.Response {
	return web.View("posts.stats", nil)
}

func Services(env *config.Env) {
	_ = env.Require("STRIPE_KEY")
	_ = env.Require("STRIPE_SECRET")
	_ = env.String("MISSING_OPTIONAL", "x")
}
