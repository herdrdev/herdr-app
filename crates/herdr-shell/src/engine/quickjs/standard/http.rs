//! Pull-style HTTP listener for trusted desktop mods.
use std::{cell::RefCell, net::IpAddr};

use rquickjs::{
    Ctx, Exception, FromJs, IntoJs, Object, Promise, Result, Value,
    function::{Func, Opt},
    module::{Declarations, Exports, ModuleDef},
};

use super::{
    super::{host, scheduler},
    http_server::{self, Actor, PendingRequest, Server},
};

pub(super) struct HttpModule;
impl ModuleDef for HttpModule {
    fn declare(declarations: &Declarations) -> Result<()> {
        declarations.declare("listen")?;
        Ok(())
    }
    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        exports.export("listen", Func::from(listen).into_js(ctx)?)?;
        Ok(())
    }
}

fn reject_unknown_keys(
    ctx: &Ctx<'_>,
    object: &Object<'_>,
    allowed: &[&str],
    api: &str,
    expected: &str,
) -> Result<()> {
    for key in object.keys::<String>() {
        let key = key?;
        if !allowed.contains(&key.as_str()) {
            return Err(Exception::throw_type(
                ctx,
                &format!("unknown option `{key}` for {api}; expected {expected}"),
            ));
        }
    }
    Ok(())
}

fn parse_u16_range(ctx: &Ctx<'_>, value: Value<'_>, min: u16, max: u16, error: &str) -> Result<u16> {
    let Some(number) = value.as_number() else {
        return Err(Exception::throw_type(ctx, error));
    };
    if !number.is_finite() || number.fract() != 0.0 || number < min as f64 || number > max as f64 {
        return Err(Exception::throw_type(ctx, error));
    }
    Ok(number as u16)
}

fn parse_optional_string<'js>(ctx: &Ctx<'js>, value: Value<'js>, error: &str) -> Result<Option<String>> {
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    String::from_js(ctx, value)
        .map(Some)
        .map_err(|_| Exception::throw_type(ctx, error))
}

fn parse_response_headers<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> Result<Vec<(String, String)>> {
    const ERROR: &str = "http.respond headers must be an object of string values";
    if value.is_null() || value.is_undefined() {
        return Ok(Vec::new());
    }
    if value.is_array() {
        return Err(Exception::throw_type(ctx, ERROR));
    }
    let Some(object) = value.into_object() else {
        return Err(Exception::throw_type(ctx, ERROR));
    };
    let mut headers = Vec::new();
    for entry in object.props::<String, Value>() {
        let (name, value) = entry?;
        let value = String::from_js(ctx, value).map_err(|_| Exception::throw_type(ctx, ERROR))?;
        headers.push((name, value));
    }
    Ok(headers)
}

fn listen<'js>(ctx: Ctx<'js>, options: Opt<Value<'js>>) -> Result<Promise<'js>> {
    if !host::capabilities().may_listen() {
        return Err(Exception::throw_type(
            &ctx,
            "http.listen requires unrestricted network access",
        ));
    }
    if crate::scope::current_view().is_none() {
        return Err(Exception::throw_type(
            &ctx,
            "http.listen requires an owning view",
        ));
    }
    let Some(options) = options.0.filter(|v| !v.is_array()).and_then(Value::into_object) else {
        return Err(Exception::throw_type(
            &ctx,
            "http.listen(options) expects an object with port and optional host",
        ));
    };
    reject_unknown_keys(&ctx, &options, &["host", "port"], "http.listen", "host or port")?;
    let host = parse_optional_string(&ctx, options.get("host")?, "http.listen host must be a string")?
        .unwrap_or_else(|| "127.0.0.1".into());
    let address = host
        .parse::<IpAddr>()
        .ok()
        .filter(|address| http_server::allowed_host(*address))
        .ok_or_else(|| Exception::throw_type(&ctx, http_server::HOST_ERROR))?;
    let port = parse_u16_range(
        &ctx,
        options.get("port")?,
        0,
        u16::MAX,
        "http.listen port must be an integer from 0 to 65535",
    )?;
    scheduler::awaiting(&ctx, "http.listen", async move {
        let (server, actor) = http_server::bind(address, port).await?;
        Ok(BoundServer { server, actor })
    })
}

struct BoundServer {
    server: Server,
    actor: Actor,
}

impl<'js> IntoJs<'js> for BoundServer {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let BoundServer { server, actor } = self;
        let object = Object::new(ctx.clone())?;
        object.set("port", server.port)?;
        let incoming = server.clone();
        object.set(
            "nextRequest",
            Func::from(move |ctx: Ctx<'js>| {
                let server = incoming.clone();
                scheduler::awaiting(&ctx, "http.nextRequest", async move {
                    server.next().await.map(NextRequest)
                })
            }),
        )?;
        let closer = server.clone();
        object.set(
            "close",
            Func::from(move |ctx: Ctx<'js>| {
                let server = closer.clone();
                server.stop();
                scheduler::awaiting(&ctx, "http.close", async move {
                    server.closed().await;
                    Ok(())
                })
            }),
        )?;
        // Owner cancellation records the closing address and drops this future,
        // releasing the listening socket and every active connection.
        scheduler::spawn_owned(
            ctx,
            "http.listener",
            move || server.note_closing(),
            actor.run(),
        )?;
        Ok(object.into_value())
    }
}

struct NextRequest(Option<PendingRequest>);
impl<'js> IntoJs<'js> for NextRequest {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let Some(request) = self.0 else {
            return Ok(Value::new_null(ctx.clone()));
        };
        let object = Object::new(ctx.clone())?;
        object.set("method", request.method)?;
        object.set("path", request.path)?;
        let headers = Object::new(ctx.clone())?;
        headers.set_prototype(None)?;
        for (name, value) in request.headers {
            let separator = if name == "cookie" { "; " } else { ", " };
            let joined = match headers.get::<_, Option<String>>(name.as_str())? {
                Some(previous) => format!("{previous}{separator}{value}"),
                None => value,
            };
            headers.set(name.as_str(), joined)?;
        }
        object.set("headers", headers)?;
        object.set("body", request.body)?;
        let exchange = RefCell::new(Some(request.exchange));
        object.set(
            "respond",
            Func::from(
                move |ctx: Ctx<'js>, options: Opt<Value<'js>>| -> Result<Promise<'js>> {
                    let Some(options) = options.0.filter(|v| !v.is_array()).and_then(Value::into_object) else {
                        return Err(Exception::throw_type(
                            &ctx,
                            "http.respond(response) expects an object with status and optional headers or body",
                        ));
                    };
                    reject_unknown_keys(
                        &ctx,
                        &options,
                        &["status", "headers", "body"],
                        "http.respond",
                        "status, headers, or body",
                    )?;
                    let status = parse_u16_range(
                        &ctx,
                        options.get("status")?,
                        200,
                        599,
                        "http.respond requires status 200-599",
                    )?;
                    let headers = parse_response_headers(&ctx, options.get("headers")?)?;
                    let body = parse_optional_string(
                        &ctx,
                        options.get("body")?,
                        "http.respond body must be a string",
                    )?
                    .unwrap_or_default();
                    let response = http_server::reply(status, headers, body)
                        .map_err(|message| Exception::throw_type(&ctx, &message))?;
                    let exchange = exchange.borrow_mut().take().ok_or_else(|| {
                        Exception::throw_type(&ctx, "http.respond: request already answered")
                    })?;
                    scheduler::awaiting(&ctx, "http.respond", exchange.respond(response))
                },
            ),
        )?;
        Ok(object.into_value())
    }
}
