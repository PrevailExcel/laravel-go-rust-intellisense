use laravel::config::Section;

#[derive(Debug, Clone, Section)]
pub struct Stripe {
    #[env("STRIPE_KEY", required)]
    pub key: String,
}

fn lifetime(env: &Env) -> u64 {
    env.get("SESSION_LIFETIME").unwrap_or(120)
}
