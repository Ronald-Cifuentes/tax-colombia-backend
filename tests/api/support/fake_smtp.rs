use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Default)]
pub struct Mailbox {
    pub messages: Arc<Mutex<Vec<String>>>,
}

impl Mailbox {
    pub fn received(&self) -> Vec<String> {
        self.messages.lock().expect("mailbox lock").clone()
    }
}

fn reply(command: &str) -> &'static [u8] {
    if command.starts_with("EHLO") {
        b"250-fake.smtp\r\n250-AUTH PLAIN LOGIN\r\n250 8BITMIME\r\n"
    } else if command.starts_with("AUTH") {
        b"235 authenticated\r\n"
    } else if command.starts_with("DATA") {
        b"354 go ahead\r\n"
    } else if command.starts_with("QUIT") {
        b"221 bye\r\n"
    } else {
        b"250 ok\r\n"
    }
}

async fn converse(socket: TcpStream, mailbox: Mailbox) {
    let (reader, mut writer) = socket.into_split();
    let mut lines = BufReader::new(reader).lines();
    let _ = writer.write_all(b"220 fake.smtp ESMTP\r\n").await;
    let mut message = String::new();
    let mut in_data = false;
    while let Ok(Some(line)) = lines.next_line().await {
        if in_data && line == "." {
            in_data = false;
            mailbox
                .messages
                .lock()
                .expect("mailbox lock")
                .push(std::mem::take(&mut message));
            let _ = writer.write_all(b"250 queued\r\n").await;
        } else if in_data {
            message.push_str(&line);
            message.push('\n');
        } else {
            let command = line.to_ascii_uppercase();
            in_data = command.starts_with("DATA");
            let _ = writer.write_all(reply(&command)).await;
            if command.starts_with("QUIT") {
                break;
            }
        }
    }
}

pub async fn start() -> (u16, Mailbox) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("smtp listener");
    let port = listener.local_addr().expect("smtp address").port();
    let mailbox = Mailbox::default();
    let stored = mailbox.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(converse(socket, stored.clone()));
        }
    });
    (port, mailbox)
}
