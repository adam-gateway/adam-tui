//! Adam on a server, over A2A.
use crate::http;
use crate::wire::{self, KNOWN, MODEL, TIER};
use a2a::{A2AError, CancelTaskRequest, GetTaskRequest, Message, SendMessageConfiguration, SendMessageRequest, StreamResponse, SubscribeToTaskRequest};
use a2a_client::jsonrpc::JsonRpcTransport;
use a2a_client::middleware::CallInterceptor;
use a2a_client::{A2AClient, ServiceParams, Transport};
use adam_tui_core::{About, Answer, Answers, Event, Events, Fault, Keys, Model, Place, Say, checked_url, line};
use async_trait::async_trait;
use futures::{StreamExt as _, stream::BoxStream};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

type Client = A2AClient<Box<dyn Transport>>;
type Stream = BoxStream<'static, Result<StreamResponse, A2AError>>;

/// Adds the key and what this client understands to every call.
struct Headers {
    keys: Arc<dyn Keys>,
    active: Vec<String>,
}

#[async_trait]
impl CallInterceptor for Headers {
    async fn before(&self, _method: &str, params: &mut ServiceParams) -> Result<(), A2AError> {
        // The words of the fault reach the person through `fault`.
        let key = self.keys.key().await.map_err(|e| A2AError::new(SIGN_IN, e.to_string()))?;
        if let Some(key) = key {
            params.insert("Authorization".into(), vec![format!("Bearer {key}")]);
        }
        if !self.active.is_empty() {
            params.insert("A2A-Extensions".into(), vec![self.active.join(", ")]);
        }
        Ok(())
    }
}

/// A code of ours: the key could not be had.
const SIGN_IN: i32 = -1;

pub struct Server {
    client: Arc<Client>,
    about: About,
    active: Vec<String>,
}

fn fault(e: A2AError) -> Fault {
    let text = line(&e.message);
    if e.code == SIGN_IN || ["401", "403", "unauthorized", "Unauthorized"].iter().any(|w| text.contains(w)) {
        Fault::SignIn(if e.code == SIGN_IN { text } else { "The server does not take your key. Sign in again.".into() })
    } else {
        Fault::Failed(if text.is_empty() { "The server did not say what went wrong.".into() } else { text })
    }
}

fn events_of(mut from: mpsc::Receiver<Event>) -> Events {
    futures::stream::poll_fn(move |cx| from.poll_recv(cx)).boxed()
}

impl Server {
    pub async fn connect(address: &str, keys: Arc<dyn Keys>) -> Result<Self, Fault> {
        let url = checked_url(address)?;
        let card = http::get(&url.join("/.well-known/agent-card.json").map_err(Fault::new)?, None).await?;
        let speaks = card.body["supportedInterfaces"].as_array().and_then(|all| all.iter().find(|i| i["protocolBinding"] == "JSONRPC"));
        let Some(speaks) = speaks.filter(|_| card.ok()) else {
            return Err(Fault::Failed(format!("No Adam that speaks A2A answers at {}.", url.host_str().unwrap_or(address))));
        };
        // The card may name a path, never another server: the key goes only to the one the person named.
        let named = speaks["url"].as_str().and_then(|u| checked_url(u).ok()).filter(|u| u.origin() == url.origin());
        let extensions = card.body["capabilities"]["extensions"].as_array().cloned().unwrap_or_default();
        let listed = |uri: &str| extensions.iter().find(|e| e["uri"] == uri);
        let active: Vec<String> = KNOWN.iter().filter(|uri| listed(uri).is_some()).map(|s| (*s).to_owned()).collect();
        let params = listed(MODEL).map_or(&Value::Null, |e| &e["params"]);
        let model = |v: &Value| v.as_str().or_else(|| v["id"].as_str()).or_else(|| v["model"].as_str()).map(line);
        let choices = params["choices"].as_array().or_else(|| params["models"].as_array());
        let own = model(&params["defaultModel"]);
        let mut models: Vec<Model> = choices.into_iter().flatten().filter_map(model).map(|id| Model { id, window: None }).collect();
        if let Some(own) = own.as_ref().filter(|o| !models.iter().any(|m| m.id == **o)) {
            models.insert(0, Model { id: own.clone(), window: None });
        }
        let about = About { agent: card.body["name"].as_str().map_or_else(|| "Adam".into(), line), models, model: own, modes: listed(TIER).is_some() };
        let endpoint = named.as_ref().unwrap_or(&url).to_string();
        let transport = JsonRpcTransport::new(http::client(&endpoint)?, endpoint);
        let headers = Headers { keys, active: active.iter().filter(|uri| !wire::per_message(uri)).cloned().collect() };
        let client = A2AClient::new(Box::new(transport) as Box<dyn Transport>).with_interceptors(vec![Arc::new(headers)]);
        // A question about a task that nobody has: only a server that does not take the key refuses it as such.
        let nothing = GetTaskRequest { id: "00000000-0000-4000-8000-000000000000".into(), history_length: Some(0), tenant: None };
        if let Err(e) = client.get_task(&nothing).await
            && let refused @ Fault::SignIn(_) = fault(e)
        {
            return Err(refused);
        }
        Ok(Self { client: Arc::new(client), about, active })
    }

    async fn send(&self, message: Message, run: Option<&str>) -> Result<Events, Fault> {
        let ask = SendMessageRequest { message, configuration: None, metadata: None, tenant: None };
        let stream = self.client.send_streaming_message(&ask).await.map_err(fault)?;
        Ok(self.listen(stream, run))
    }

    fn listen(&self, stream: Stream, run: Option<&str>) -> Events {
        let (to, events) = mpsc::channel(256);
        tokio::spawn(listen(self.client.clone(), stream, run.map(str::to_owned), to));
        events_of(events)
    }
}

/// Passes on what the stream says. A cut line only ends the stream: the server keeps the work, so it is looked for until it
/// answers, or until nobody listens any more.
async fn listen(client: Arc<Client>, mut stream: Stream, mut run: Option<String>, to: mpsc::Sender<Event>) {
    loop {
        let why = loop {
            match stream.next().await {
                Some(Ok(said)) => {
                    for event in wire::events(said) {
                        if let Event::Started { run: id, .. } = &event {
                            run = Some(id.clone());
                        }
                        let last = event.is_last();
                        if to.send(event).await.is_err() || last {
                            return;
                        }
                    }
                }
                Some(Err(e)) => break Some(e),
                None => break None,
            }
        };
        let Some(id) = run.clone() else {
            let text = why.map_or_else(|| "The server ended without an answer.".into(), |e| fault(e).to_string());
            let _ = to.send(Event::Failed(text)).await;
            return;
        };
        if to.send(Event::Lost).await.is_err() {
            return;
        }
        let mut pause = Duration::from_millis(500);
        stream = loop {
            tokio::select! {
                () = to.closed() => return,
                () = tokio::time::sleep(pause) => {}
            }
            pause = (pause * 2).min(Duration::from_secs(30));
            match again(&client, &id).await {
                Ok(Again::Works(stream)) => break stream,
                Ok(Again::Rests(events)) => {
                    for event in [Event::Back].into_iter().chain(events) {
                        let _ = to.send(event).await;
                    }
                    return;
                }
                Err(Fault::SignIn(text)) => {
                    let _ = to.send(Event::Failed(text)).await;
                    return;
                }
                Err(Fault::Failed(_)) => {}
            }
        };
        if to.send(Event::Back).await.is_err() {
            return;
        }
    }
}

enum Again {
    Works(Stream),
    Rests(Vec<Event>),
}

async fn again(client: &Client, run: &str) -> Result<Again, Fault> {
    let ask = GetTaskRequest { id: run.into(), history_length: Some(0), tenant: None };
    let task = client.get_task(&ask).await.map_err(fault)?;
    let events = wire::task_events(task);
    if events.last().is_some_and(Event::is_last) {
        return Ok(Again::Rests(events));
    }
    let ask = SubscribeToTaskRequest { id: run.into(), tenant: None };
    client.subscribe_to_task(&ask).await.map(Again::Works).map_err(fault)
}

#[async_trait]
impl Place for Server {
    fn about(&self) -> &About {
        &self.about
    }

    async fn say(&self, mut say: Say) -> Result<Events, Fault> {
        // The server's own model is no pick: it refuses its name.
        say.how.model = say.how.model.filter(|model| Some(model) != self.about.model.as_ref());
        self.send(wire::said(&say, &self.active), None).await
    }

    async fn follow(&self, _chat: &str, run: &str) -> Result<Events, Fault> {
        match again(&self.client, run).await? {
            Again::Works(stream) => Ok(self.listen(stream, Some(run))),
            Again::Rests(events) => {
                let (to, out) = mpsc::channel(events.len().max(1));
                for event in events {
                    let _ = to.try_send(event);
                }
                Ok(events_of(out))
            }
        }
    }

    async fn steer(&self, chat: &str, run: &str, text: &str) -> Result<(), Fault> {
        let now = SendMessageConfiguration {
            accepted_output_modes: None,
            task_push_notification_config: None,
            history_length: Some(0),
            return_immediately: Some(true),
        };
        let message = wire::words_to(chat, run, text, &self.active);
        let ask = SendMessageRequest { message, configuration: Some(now), metadata: None, tenant: None };
        self.client.send_message(&ask).await.map(|_| ()).map_err(fault)
    }

    async fn answer(&self, chat: &str, run: &str, call: &str, answer: Answer) -> Result<Events, Fault> {
        self.send(wire::answer(chat, run, call, &answer, &self.active), Some(run)).await
    }

    async fn reply(&self, chat: &str, run: &str, text: &str) -> Result<Events, Fault> {
        self.send(wire::words_to(chat, run, text, &self.active), Some(run)).await
    }

    async fn choose(&self, chat: &str, run: &str, answers: Answers) -> Result<Events, Fault> {
        self.send(wire::chosen(chat, run, &answers, &self.active)?, Some(run)).await
    }

    async fn stop(&self, run: &str) -> Result<(), Fault> {
        let ask = CancelTaskRequest { id: run.into(), metadata: None, tenant: None };
        self.client.cancel_task(&ask).await.map(|_| ()).map_err(fault)
    }

    async fn close(&self) {}
}
