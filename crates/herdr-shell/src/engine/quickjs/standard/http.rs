//! Pull-style HTTP listener for trusted desktop mods.
use std::{cell::RefCell, net::IpAddr, rc::Rc, time::Duration};

use rquickjs::{
    Ctx, Exception, FromJs, IntoJs, Object, Promise, Result, TypedArray, Value,
    function::{Func, Opt},
    module::{Declarations, Exports, ModuleDef},
};

use super::{
    super::{host, scheduler},
    http_server::{self, Actor, ListenerMeta, PendingRequest, ResponseStream, Server},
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

fn parse_u64_range(ctx: &Ctx<'_>, value: Value<'_>, min: u64, max: u64, error: &str) -> Result<u64> {
    let Some(number) = value.as_number() else {
        return Err(Exception::throw_type(ctx, error));
    };
    if !number.is_finite() || number.fract() != 0.0 || number < min as f64 || number > max as f64 {
        return Err(Exception::throw_type(ctx, error));
    }
    Ok(number as u64)
}

fn parse_optional_string<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    error: &str,
) -> Result<Option<String>> {
    if value.is_null() || value.is_undefined() {
        return Ok(None);
    }
    String::from_js(ctx, value)
        .map(Some)
        .map_err(|_| Exception::throw_type(ctx, error))
}

fn parse_optional_bool(ctx: &Ctx<'_>, value: Value<'_>, error: &str) -> Result<bool> {
    if value.is_null() || value.is_undefined() {
        return Ok(false);
    }
    value
        .as_bool()
        .ok_or_else(|| Exception::throw_type(ctx, error))
}

fn parse_bytes<'js>(ctx: &Ctx<'js>, value: Value<'js>, type_error: &str) -> Result<Vec<u8>> {
    if value.is_string() {
        return Ok(String::from_js(ctx, value)?.into_bytes());
    }
    let bytes = TypedArray::<u8>::from_js(ctx, value)
        .map_err(|_| Exception::throw_type(ctx, type_error))?;
    let bytes = bytes
        .as_bytes()
        .ok_or_else(|| Exception::throw_type(ctx, "detached Uint8Array is not supported"))?;
    Ok(bytes.to_vec())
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

fn parse_drain(ctx: &Ctx<'_>, options: Opt<Value<'_>>) -> Result<Duration> {
    let Some(value) = options.0 else {
        return Ok(Duration::ZERO);
    };
    if value.is_null() || value.is_undefined() {
        return Ok(Duration::ZERO);
    }
    if value.is_array() {
        return Err(Exception::throw_type(
            ctx,
            "http.close(options) expects an object with optional drainMs",
        ));
    }
    let Some(object) = value.into_object() else {
        return Err(Exception::throw_type(
            ctx,
            "http.close(options) expects an object with optional drainMs",
        ));
    };
    reject_unknown_keys(ctx, &object, &["drainMs"], "http.close", "drainMs")?;
    let drain_value: Value = object.get("drainMs")?;
    if drain_value.is_null() || drain_value.is_undefined() {
        return Ok(Duration::ZERO);
    }
    let ms = parse_u64_range(
        ctx,
        drain_value,
        0,
        http_server::MAX_DRAIN_MS,
        "http.close drainMs must be an integer from 0 to 10000",
    )?;
    Ok(Duration::from_millis(ms))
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
            "http.listen(options) expects an object with port and optional host or allowCrossOrigin",
        ));
    };
    reject_unknown_keys(
        &ctx,
        &options,
        &["host", "port", "allowCrossOrigin"],
        "http.listen",
        "host, port, or allowCrossOrigin",
    )?;
    let host = parse_optional_string(&ctx, options.get("host")?, "http.listen host must be a string")?
        .unwrap_or_else(|| "127.0.0.1".into());
    let address = host
        .parse::<IpAddr>()
        .ok()
        .filter(|address| http_server::allowed_host(*address))
        .ok_or_else(|| Exception::throw_type(&ctx, http_server::HOST_ERROR))?;
    let port = parse_u64_range(
        &ctx,
        options.get("port")?,
        0,
        u16::MAX as u64,
        "http.listen port must be an integer from 0 to 65535",
    )? as u16;
    let allow_cross_origin = parse_optional_bool(
        &ctx,
        options.get("allowCrossOrigin")?,
        "http.listen allowCrossOrigin must be a boolean",
    )?;
    let runtime_id = crate::scope::current_runtime()
        .map(|runtime| Rc::as_ptr(&runtime) as usize)
        .unwrap_or(0);
    let application = crate::scope::policy().application().to_owned();
    let meta = ListenerMeta {
        runtime_id,
        application,
        allow_cross_origin,
    };
    scheduler::awaiting(&ctx, "http.listen", async move {
        let (server, actor) = http_server::bind(address, port, meta).await?;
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
            Func::from(move |ctx: Ctx<'js>, options: Opt<Value<'js>>| -> Result<Promise<'js>> {
                let drain = parse_drain(&ctx, options)?;
                let server = closer.clone();
                server.stop(drain);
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

struct JsResponseStream(ResponseStream);

impl<'js> IntoJs<'js> for JsResponseStream {
    fn into_js(self, ctx: &Ctx<'js>) -> Result<Value<'js>> {
        let stream = self.0;
        let object = Object::new(ctx.clone())?;
        let writer = stream.clone();
        object.set(
            "write",
            Func::from(move |ctx: Ctx<'js>, chunk: Opt<Value<'js>>| -> Result<Promise<'js>> {
                let Some(value) = chunk.0.filter(|v| !v.is_null() && !v.is_undefined()) else {
                    return Err(Exception::throw_type(
                        &ctx,
                        "http.stream.write(chunk) expects a string or Uint8Array",
                    ));
                };
                let bytes = parse_bytes(
                    &ctx,
                    value,
                    "http.stream.write(chunk) expects a string or Uint8Array",
                )?;
                if bytes.len() > http_server::BODY_LIMIT {
                    return Err(Exception::throw_type(
                        &ctx,
                        "http.stream chunk exceeds 1 MiB",
                    ));
                }
                let writer = writer.clone();
                scheduler::awaiting(&ctx, "http.stream.write", async move {
                    writer.write(bytes).await
                })
            }),
        )?;
        object.set(
            "close",
            Func::from(move |ctx: Ctx<'js>| -> Result<Promise<'js>> {
                let stream = stream.clone();
                scheduler::awaiting(&ctx, "http.stream.close", async move {
                    stream.close().await
                })
            }),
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
        object.set("remoteIp", request.remote_ip)?;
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
        let disconnect_outcome = request.outcome;
        object.set(
            "waitDisconnect",
            Func::from(move |ctx: Ctx<'js>| {
                let outcome = disconnect_outcome.clone();
                scheduler::awaiting(&ctx, "http.waitDisconnect", async move {
                    Ok(outcome.wait_disconnect().await)
                })
            }),
        )?;
        let exchange = Rc::new(RefCell::new(Some(request.exchange)));
        let respond_exchange = Rc::clone(&exchange);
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
                    let status = parse_u64_range(
                        &ctx,
                        options.get("status")?,
                        200,
                        599,
                        "http.respond requires status 200-599",
                    )? as u16;
                    let headers = parse_response_headers(&ctx, options.get("headers")?)?;
                    let body_value: Value = options.get("body")?;
                    let body = if body_value.is_null() || body_value.is_undefined() {
                        Vec::new()
                    } else {
                        parse_bytes(
                            &ctx,
                            body_value,
                            "http.respond body must be a string or Uint8Array",
                        )?
                    };
                    http_server::validate_body_len(body.len())
                        .map_err(|message| Exception::throw_type(&ctx, &message))?;
                    let head = http_server::reply_head(status, headers)
                        .map_err(|message| Exception::throw_type(&ctx, &message))?;
                    let exchange = respond_exchange.borrow_mut().take().ok_or_else(|| {
                        Exception::throw_type(&ctx, "http.respond: request already answered")
                    })?;
                    scheduler::awaiting(&ctx, "http.respond", exchange.respond(head, body))
                },
            ),
        )?;
        object.set(
            "stream",
            Func::from(
                move |ctx: Ctx<'js>, options: Opt<Value<'js>>| -> Result<Promise<'js>> {
                    let Some(options) = options.0.filter(|v| !v.is_array()).and_then(Value::into_object) else {
                        return Err(Exception::throw_type(
                            &ctx,
                            "http.stream(response) expects an object with status and optional headers",
                        ));
                    };
                    reject_unknown_keys(
                        &ctx,
                        &options,
                        &["status", "headers"],
                        "http.stream",
                        "status or headers",
                    )?;
                    let status = parse_u64_range(
                        &ctx,
                        options.get("status")?,
                        200,
                        599,
                        "http.respond requires status 200-599",
                    )? as u16;
                    let headers = parse_response_headers(&ctx, options.get("headers")?)?;
                    let head = http_server::reply_head(status, headers)
                        .map_err(|message| Exception::throw_type(&ctx, &message))?;
                    let exchange = exchange.borrow_mut().take().ok_or_else(|| {
                        Exception::throw_type(&ctx, "http.respond: request already answered")
                    })?;
                    scheduler::awaiting(&ctx, "http.stream", async move {
                        exchange.start_stream(head).await.map(JsResponseStream)
                    })
                },
            ),
        )?;
        Ok(object.into_value())
    }
}
