//! The application the browser tests visit: pages for every kind of interaction, users, and
//! Dusk's service provider.

use laravel::auth::{Authenticatable, RememberToken};
use laravel::axum::response::Html;
use laravel::config::Env;
use laravel::hash::PasswordHash;
use laravel::http::Response;
use laravel::model::{self, model};
use laravel::prelude::*;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
}

laravel::db::migrations!(fn migrations = "tests/migrations");

pub fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><title>{title}</title></head><body>{body}</body></html>"#
    ))
}

const HOME: &str = r##"
<nav class="main"><a href="/form">Go to the form</a> <a href="/form" style="display:none">Hidden link</a></nav>
<h1>Welcome</h1>
<p dusk="greeting">Hello, Taylor</p>
<p id="secret" style="display:none">Secret</p>
<ul class="items"><li>One</li><li>Two</li><li>Three</li></ul>
<div class="card"><span class="title">Card title</span><button type="button">Card button</button></div>
<div class="other"><span class="title">Other title</span></div>
<button type="button" dusk="reveal" onclick="setTimeout(function () { var p = document.createElement('p'); p.id = 'later'; p.textContent = 'Arrived later'; document.body.appendChild(p); }, 300)">Reveal</button>
<button type="button" dusk="remove" onclick="setTimeout(function () { document.querySelector('[dusk=greeting]').remove(); }, 300)">Remove</button>
<button type="button" dusk="go" onclick="setTimeout(function () { window.location = '/form'; }, 200)">Go</button>
<button type="button" dusk="reload" onclick="window.location.reload()">Reload</button>
<button type="button" dusk="log" onclick="console.log('logged from the page')">Log</button>
<button type="button" dusk="flag" onclick="setTimeout(function () { window.flag = 'raised'; }, 200)">Flag</button>
<a href="#section-2" dusk="fragment">Section 2</a>
"##;

const FORM: &str = r##"
<form method="post" action="/submit" enctype="application/x-www-form-urlencoded">
  <input name="name" value="">
  <input name="email" id="email" value="old@example.com">
  <textarea name="bio"></textarea>
  <select name="plan"><option value="free">Free</option><option value="pro">Pro</option><option value="team" disabled>Team</option></select>
  <select name="tags[]" multiple><option value="php">PHP</option><option value="rust">Rust</option><option value="go">Go</option></select>
  <input type="radio" name="size" value="small"><input type="radio" name="size" value="large">
  <input type="checkbox" name="terms" value="yes">
  <input type="checkbox" name="news" value="weekly" checked>
  <input type="checkbox" name="mixed" id="mixed">
  <input type="file" name="avatar">
  <input name="locked" disabled value="fixed">
  <button type="button" name="later" disabled>Later</button>
  <input type="submit" name="save" value="Save profile">
</form>
<script>document.getElementById('mixed').indeterminate = true;</script>
"##;

const INTERACTIONS: &str = r##"
<p id="log"></p>
<script>function log(text) { document.getElementById('log').textContent += text + ';'; }</script>
<input id="keys" onkeydown="log(event.key + (event.shiftKey ? '+shift' : ''))">
<input id="focus-me" onfocus="log('focused')">
<button type="button" id="alert" onclick="alert('Hello there')">Alert</button>
<button type="button" id="confirm" onclick="log(confirm('Sure?') ? 'yes' : 'no')">Confirm</button>
<button type="button" id="prompt" onclick="log('name=' + prompt('Your name?'))">Prompt</button>
<div id="double" ondblclick="log('double')" style="width:100px;height:30px;background:#eee">Double</div>
<div id="context" oncontextmenu="log('context'); return false;" style="width:100px;height:30px;background:#ddd">Context</div>
<div id="hover" onmouseover="log('hover')" style="width:100px;height:30px;background:#ccc">Hover</div>
<div id="drag" style="position:absolute;left:300px;top:300px;width:40px;height:40px;background:#f00"
     onmousedown="window.start = [event.clientX, event.clientY]"></div>
<script>document.addEventListener('mouseup', function (event) { if (window.start) { log('moved ' + (event.clientX - window.start[0]) + ',' + (event.clientY - window.start[1])); window.start = null; } });</script>
<button type="button" id="xpath" onclick="log('xpath')">XPath</button>
<iframe id="frame" srcdoc="<p id='inside'>Inside the frame</p><input name='framed'>" style="height:60px"></iframe>
<button type="button" id="slow" onclick="var b = this; b.disabled = true; setTimeout(function () { b.disabled = false; }, 300)">Slow</button>
<input id="value-target" value="before">
<button type="button" id="event" onclick="setTimeout(function () { document.dispatchEvent(new Event('ready')); }, 200)">Event</button>
"##;

async fn home() -> Html<String> {
    page("Home", HOME)
}

async fn form() -> Html<String> {
    page("Form", FORM)
}

async fn interactions() -> Html<String> {
    page("Interactions", INTERACTIONS)
}

async fn submit(request: Request) -> Html<String> {
    let body = request.content().cloned().unwrap_or_default();
    let shown: String = url::form_urlencoded::parse(&body)
        .filter(|(name, _)| name != "_token")
        .map(|(name, value)| format!("<li>{name}={value}</li>"))
        .collect();
    page("Submitted", &format!("<ul id=\"submitted\">{shown}</ul>"))
}

async fn cookie() -> Response {
    Response::new("Cookie set").with_cookie(("flavor", "chocolate"))
}

async fn redirect() -> laravel::Result<Redirect> {
    Ok(Redirect::to(laravel::url::to("/form")))
}

async fn dashboard(auth: laravel::auth::Auth<User>) -> laravel::Result<Html<String>> {
    Ok(match auth.user().await? {
        Some(user) => page("Dashboard", &format!("<h1>Hello, {}</h1>", user.name)),
        None => page("Dashboard", "<h1>Hello, guest</h1>"),
    })
}

fn web(route: &mut Router) {
    route.get("/", home);
    route.get("/form", form);
    route.post("/submit", submit);
    route.get("/interactions", interactions);
    route.get("/cookie", cookie);
    route.get("/redirect", redirect);
    route.get("/dashboard", dashboard);
}

pub fn create() -> Application {
    create_in(".")
}

/// The application, with its root directory at `base`, where the commands write.
pub fn create_in(base: &str) -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_BASE_PATH", base.to_owned()),
            ("APP_ENV", "testing".to_owned()),
            ("APP_DEBUG", "true".to_owned()),
            ("APP_URL", "https://dusk.test".to_owned()),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".to_owned(),
            ),
            ("BCRYPT_ROUNDS", "4".to_owned()),
            ("CACHE_STORE", "memory".to_owned()),
            ("SESSION_DRIVER", "memory".to_owned()),
            ("DATABASE_URL", "sqlite::memory:".to_owned()),
        ]))
        .with_migrations(migrations())
        .with_auth(|auth, _| {
            auth.session::<model::Users<User>>();
        })
        .with_providers(|providers| {
            providers.add(dusk::DuskServiceProvider::<model::Users<User>>::new());
        })
        .with_routing(|routing, _| {
            routing.web(web);
        })
        .refresh_database()
        .create()
}
