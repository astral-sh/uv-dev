use anyhow::{Result, ensure};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

pub(crate) struct SimpleServer(TcpListener);

impl SimpleServer {
    pub(crate) async fn new() -> Result<Self> {
        Ok(Self(TcpListener::bind("127.0.0.1:0").await?))
    }

    pub(crate) fn uri(&self) -> Result<String> {
        Ok(format!("http://{}/foo", self.0.local_addr()?))
    }

    /// Closing a socket with unread request data can reset the connection and
    /// discard the response. These GET requests end at the blank line.
    pub(crate) async fn accept_get(&self) -> Result<TcpStream> {
        let (stream, _) = self.0.accept().await?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        ensure!(
            line == "GET /foo HTTP/1.1\r\n",
            "unexpected request: {line:?}"
        );
        tracing::debug!("Received {line:?}");
        loop {
            line.clear();
            ensure!(
                reader.read_line(&mut line).await? != 0,
                "incomplete request"
            );
            if line == "\r\n" {
                return Ok(reader.into_inner());
            }
        }
    }

    pub(crate) async fn respond(&self, response: &[u8]) -> Result<()> {
        let mut stream = self.accept_get().await?;
        stream.write_all(response).await?;
        stream.shutdown().await?;
        Ok(())
    }
}
