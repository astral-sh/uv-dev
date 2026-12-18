use futures::future::BoxFuture;
use std::error::Error;
use std::fmt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

type CustomMessageHandler = Box<
    dyn Fn(TcpStream) -> BoxFuture<'static, Result<(), Box<dyn std::error::Error>>> + Send + Sync,
>;

/// Serves raw HTTP responses in the order specified by a test.
pub(crate) struct SimpleServer {
    listener: TcpListener,
    port: u16,
    host: String,
    raw_http_responses: Vec<String>,
    calls_counter: usize,
    custom_handler: Option<CustomMessageHandler>,
}

/// Request-Line = Method SP Request-URI SP HTTP-Version CRLF
struct Request<'a> {
    method: &'a str,
    uri: &'a str,
    http_version: &'a str,
}

impl fmt::Display for Request<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {}\r\n", self.method, self.uri, self.http_version)
    }
}

impl SimpleServer {
    /// The operating system chooses an available port for `None` or `Some(0)`.
    pub(crate) async fn new(
        host: &str,
        port: Option<u16>,
        raw_http_responses: Vec<String>,
    ) -> Result<Self, anyhow::Error> {
        let port = port.unwrap_or(0);
        let listener = TcpListener::bind(format!("{host}:{port}")).await?;

        let port = listener.local_addr()?.port();

        Ok(Self {
            listener,
            port,
            host: host.to_string(),
            raw_http_responses,
            calls_counter: 0,
            custom_handler: None,
        })
    }

    pub(crate) fn set_custom_handler(
        &mut self,
        custom_handler: impl Fn(TcpStream) -> BoxFuture<'static, Result<(), Box<dyn std::error::Error>>>
        + Send
        + Sync
        + 'static,
    ) -> &mut Self {
        self.custom_handler.replace(Box::new(custom_handler));
        self
    }

    /// The URI the server listens on.
    pub(crate) fn uri(&self) -> String {
        format!("http://{}:{}", self.host, self.port)
    }

    /// Starts the `TcpListener` and handles the requests.
    pub(crate) async fn start(mut self) {
        loop {
            match self.listener.accept().await {
                Ok((stream, _)) => {
                    match self.handle_connection(stream).await {
                        Ok(()) => (),
                        Err(e) => {
                            tracing::debug!("Error handling connection: {e}");
                        }
                    }
                    self.calls_counter += 1;
                }
                Err(e) => {
                    tracing::debug!("Connection failed: {e}");
                }
            }
        }
    }

    /// Respond with HTTP 400 if the request line is malformed.
    async fn handle_connection(&self, mut stream: TcpStream) -> Result<(), Box<dyn Error>> {
        if let Some(ref custom_handler) = self.custom_handler {
            return custom_handler(stream).await;
        }

        let mut buffer = vec![0; 1024];

        let n = stream.read(&mut buffer).await.unwrap();

        let request = String::from_utf8_lossy(&buffer[..n]);
        let request_line = request.lines().next().unwrap();

        let response = match Self::parse_request_line(request_line) {
            Ok(request) => {
                tracing::debug!("== Request == \n{request}\n=============");
                self.get_response().clone()
            }
            Err(e) => {
                tracing::debug!("++ Bad request: {e} ++++++");
                Self::get_bad_request_response()
            }
        };

        tracing::debug!("-- Response --\n{response}\n--------------");
        stream.write_all(response.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();

        Ok(())
    }

    /// Check for a method, URI and HTTP version without validating their contents.
    fn parse_request_line(request: &str) -> Result<Request<'_>, Box<dyn Error>> {
        let mut parts = request.split_whitespace();

        let method = parts.next().ok_or("Method not specified")?;

        let uri = parts.next().ok_or("URI not specified")?;

        let http_version = parts.next().ok_or("HTTP version not specified")?;

        Ok(Request {
            method,
            uri,
            http_version,
        })
    }

    /// Returns the response to use based on the calls counter.
    /// It uses a round-robin mechanism.
    fn get_response(&self) -> String {
        let index = if self.calls_counter >= self.raw_http_responses.len() {
            self.raw_http_responses.len() % self.calls_counter
        } else {
            self.calls_counter
        };
        self.raw_http_responses[index].clone()
    }

    /// Returns the raw HTTP response in case of a 400 Bad Request.
    fn get_bad_request_response() -> String {
        "HTTP/1.1 400 Bad Request\r\n\r\n".to_string()
    }
}
