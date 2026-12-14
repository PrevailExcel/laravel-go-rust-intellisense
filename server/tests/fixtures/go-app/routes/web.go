package routes

import (
	"go.laravel.com/config"
	"go.laravel.com/routing"

	"app/handlers/posts"
)

func Web(route *routing.Router, cfg *config.Config) {
	route.Get("/", posts.Index).Name("home")
	route.Resource("posts", routing.Resource{Index: posts.Index, Show: posts.Show, Store: posts.Store})
	admin := route.Prefix("/admin").Name("admin.")
	admin.Get("/stats", posts.Stats).Name("stats")
	route.Inertia("/about", "Abuot")
}
