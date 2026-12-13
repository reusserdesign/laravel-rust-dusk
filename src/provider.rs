//! The routes that log browsers in, and the commands, after `Laravel\Dusk\DuskServiceProvider`
//! and Dusk's `UserController`.

use std::any::type_name;
use std::fmt;
use std::marker::PhantomData;

use laravel::auth::{Auth, Authenticatable, UserProvider};
use laravel::config::app::Environment;
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use laravel::http::{Json, Request};
use laravel::routing::Params;
use serde_json::{Value, json};

use crate::console::{
    ChromeDriverCommand, ComponentCommand, DuskCommand, FailsCommand, InstallCommand, MakeCommand, PageCommand,
    PurgeCommand,
};

/// Dusk's service provider, for the application's user provider `P`, such as
/// `model::Users<User>`.
///
/// Outside production, it adds three routes to the `web` group, under `DUSK_PATH` (`_dusk` unless
/// set) and on `DUSK_DOMAIN` when set:
///
/// | Route | |
/// | --- | --- |
/// | `GET /_dusk/login/{userId}/{guard?}` | Log in as the user with this ID, or this email address |
/// | `GET /_dusk/logout/{guard?}` | Log out |
/// | `GET /_dusk/user/{guard?}` | The logged-in user's `id` and `className`, as JSON, or `[]` |
///
/// Laravel for Rust has one session guard, so the `guard` segment is accepted and ignored. In every
/// environment, it adds the `dusk`, `dusk:fails`, `dusk:install`, `dusk:chrome-driver`,
/// `dusk:make`, `dusk:page`, `dusk:component`, and `dusk:purge` commands.
///
/// ```no_run
/// # use laravel::auth::{Authenticatable, UserProvider};
/// # fn example<P: UserProvider>() {
/// laravel::Application::configure().with_providers(|providers| {
///     providers.add(dusk::DuskServiceProvider::<P>::new());
/// });
/// # }
/// ```
pub struct DuskServiceProvider<P> {
    provider: PhantomData<fn() -> P>,
}

impl<P> DuskServiceProvider<P> {
    /// The provider.
    #[must_use]
    pub const fn new() -> Self {
        Self { provider: PhantomData }
    }
}

impl<P> Default for DuskServiceProvider<P> {
    fn default() -> Self {
        Self::new()
    }
}

impl<P> fmt::Debug for DuskServiceProvider<P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DuskServiceProvider")
    }
}

impl<P: UserProvider> ServiceProvider for DuskServiceProvider<P> {
    fn register(&self, app: &mut Registrar) {
        app.commands().add::<InstallCommand>();
        app.commands().add::<DuskCommand>();
        app.commands().add::<FailsCommand>();
        app.commands().add::<MakeCommand>();
        app.commands().add::<PageCommand>();
        app.commands().add::<PurgeCommand>();
        app.commands().add::<ComponentCommand>();
        app.commands().add::<ChromeDriverCommand>();

        if matches!(app.config().app.env, Environment::Production) {
            return;
        }
        let path = std::env::var("DUSK_PATH")
            .ok()
            .filter(|path| !path.is_empty())
            .unwrap_or_else(|| "_dusk".into());
        let path = format!("/{}", path.trim_matches('/'));
        let domain = std::env::var("DUSK_DOMAIN").ok().filter(|domain| !domain.is_empty());
        app.routing().web(move |route| {
            let routes = |route: &mut laravel::routing::Router| {
                route.prefix(&path).group(|route| {
                    route.get("/login/{userId}/{guard?}", login::<P>);
                    route.get("/logout/{guard?}", logout::<P::User>);
                    route.get("/user/{guard?}", user::<P::User>);
                });
            };
            match &domain {
                Some(domain) => route.domain(domain).group(routes),
                None => routes(route),
            }
        });
    }
}

/// The user's ID as the provider takes it: a number when the ID type is one, or else the text.
fn parse_id<Id: serde::de::DeserializeOwned>(id: &str) -> Option<Id> {
    serde_json::from_str::<Value>(id)
        .ok()
        .filter(|value| value.is_number())
        .and_then(|value| serde_json::from_value(value).ok())
        .or_else(|| serde_json::from_value(Value::String(id.to_owned())).ok())
}

async fn login<P: UserProvider>(
    auth: Auth<P::User>,
    Params((id, _guard)): Params<(String, Option<String>)>,
    mut request: Request,
) -> laravel::Result<&'static str> {
    let services = laravel_http::auth::services(request.extensions_mut())?;
    let provider = P::__resolve(services.container()).await?;
    let user = if id.contains('@') {
        provider.find_for_login(&id).await?
    } else {
        match parse_id(&id) {
            Some(key) => provider.find(&key).await?,
            None => None,
        }
    };
    let user = user.ok_or_else(|| laravel::Error::msg(format!("Dusk couldn't find the user [{id}].")))?;
    auth.login(&user).await?;
    Ok("")
}

async fn logout<U: Authenticatable>(auth: Auth<U>) -> laravel::Result<&'static str> {
    auth.logout().await?;
    Ok("")
}

async fn user<U: Authenticatable>(auth: Auth<U>) -> laravel::Result<Json<Value>> {
    Ok(Json(match auth.user().await? {
        Some(user) => json!({ "id": user.auth_id(), "className": type_name::<U>() }),
        None => json!([]),
    }))
}

#[cfg(test)]
mod tests {
    use super::parse_id;

    #[test]
    fn ids_parse_into_their_type() {
        assert_eq!(parse_id::<i64>("42"), Some(42));
        assert_eq!(parse_id::<String>("42"), Some("42".to_owned()));
        assert_eq!(parse_id::<String>("abc"), Some("abc".to_owned()));
        assert_eq!(parse_id::<i64>("abc"), None);
    }
}
