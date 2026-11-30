//! Pull-style HTTP listener for trusted desktop mods.
use std::{cell::RefCell, net::IpAddr};

use rquickjs::{
    Ctx, Exception, IntoJs, Object, Promise, Result, Value,
    function::Func,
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

fn listen<'js>(ctx: Ctx<'js>, options: Object<'js>) -> Result<Promise<'js>> {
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
    let host: String = options
        .get::<_, Option<String>>("host")?
        .unwrap_or_else(|| "127.0.0.1".into());
    let address = host.parse::<IpAddr>().map_err(|_| {
        Exception::throw_type(
            &ctx,
            "http.listen host must be a loopback IP or private IPv4 address",
        )
    })?;
    if !http_server::allowed_host(address) {
        return Err(Exception::throw_type(
            &ctx,
            "http.listen host must be a loopback IP or private IPv4 address",
        ));
    }
    let port: u16 = options.get("port")?;
    scheduler::awaiting(&ctx, "http.listen", async move {
        let (server, actor) = http_server::bind(address, port)?;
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
        object.set(
            "close",
            Func::from(move |ctx: Ctx<'js>| {
                let server = server.clone();
                server.stop();
                scheduler::awaiting(&ctx, "http.close", async move {
                    server.closed().await;
                    Ok(())
                })
            }),
        )?;
        // Owner cancellation drops this future and all of its network I/O.
        // The JS object only retains channel handles, never the listener.
        scheduler::awaiting(ctx, "http.listener", actor.run())?;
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
            let joined = match headers.get::<_, Option<String>>(name.as_str())? {
                Some(previous) => format!("{previous}, {value}"),
                None => value,
            };
            headers.set(name.as_str(), joined)?;
        }
        object.set("headers", headers)?;
        object.set("body", request.body)?;
        let reply = RefCell::new(Some(request.reply));
        let completion = request.completion;
        object.set(
            "respond",
            Func::from(
                move |ctx: Ctx<'js>, options: Object<'js>| -> Result<Promise<'js>> {
                    let status = options.get::<_, u16>("status")?;
                    let body = options
                        .get::<_, Option<String>>("body")?
                        .unwrap_or_default();
                    let headers = match options.get::<_, Option<Object>>("headers")? {
                        Some(headers) => headers
                            .props::<String, String>()
                            .collect::<Result<Vec<_>>>()?,
                        None => Vec::new(),
                    };
                    let response = http_server::reply(status, headers, body)
                        .map_err(|message| Exception::throw_type(&ctx, &message))?;
                    let reply = reply.borrow_mut().take().ok_or_else(|| {
                        Exception::throw_type(&ctx, "http request already answered")
                    })?;
                    let completion = completion.clone();
                    scheduler::awaiting(&ctx, "http.respond", async move {
                        if reply.send(response).await.is_err() {
                            return match completion.try_recv() {
                                Ok(Err(message)) => Err(message),
                                _ => Err("HTTP request is no longer open".to_owned()),
                            };
                        }
                        completion
                            .recv()
                            .await
                            .map_err(|_| "HTTP listener closed".to_owned())?
                    })
                },
            ),
        )?;
        Ok(object.into_value())
    }
}
