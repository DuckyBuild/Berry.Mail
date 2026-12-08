//! Loopback TXT authority shared by mail authentication tests.
use mail_auth::{
    MessageAuthenticator,
    hickory_resolver::{
        config::{NameServerConfig, ResolverConfig},
        proto::{
            op::{Message, MessageType, ResponseCode},
            rr::{RData, Record, rdata::TXT},
        },
    },
};
use tokio::{net::UdpSocket, sync::OnceCell, task::JoinHandle};

pub struct TestDns {
    pub resolver: OnceCell<MessageAuthenticator>,
    server: JoinHandle<()>,
}
impl Drop for TestDns {
    fn drop(&mut self) {
        self.server.abort();
    }
}
impl TestDns {
    pub async fn start(records: impl Fn(&str) -> Vec<Vec<Vec<u8>>> + Send + 'static) -> Self {
        Self::with_response(move |name| {
            let values = records(name);
            let code = if values.is_empty() {
                ResponseCode::NXDomain
            } else {
                ResponseCode::NoError
            };
            (code, values)
        })
        .await
    }
    pub async fn with_response(
        records: impl Fn(&str) -> (ResponseCode, Vec<Vec<Vec<u8>>>) + Send + 'static,
    ) -> Self {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let mut ns = NameServerConfig::udp(addr.ip());
        ns.connections[0].port = addr.port();
        let mut config = ResolverConfig::default();
        config.name_servers = vec![ns];
        let resolver = MessageAuthenticator::new(config, Default::default()).unwrap();
        let server = tokio::spawn(async move {
            let mut packet = [0; 2048];
            loop {
                let (n, client) = server.recv_from(&mut packet).await.unwrap();
                let mut reply = Message::from_vec(&packet[..n]).unwrap();
                let name = reply.queries[0].name().clone();
                reply.metadata.message_type = MessageType::Response;
                reply.metadata.recursion_available = true;
                let (code, values) = records(&name.to_ascii().to_ascii_lowercase());
                reply.metadata.response_code = code;
                for value in values {
                    reply.answers.push(Record::from_rdata(
                        name.clone(),
                        300,
                        RData::TXT(TXT::try_new(value.into_iter()).unwrap()),
                    ));
                }
                server
                    .send_to(&reply.to_vec().unwrap(), client)
                    .await
                    .unwrap();
            }
        });
        Self {
            resolver: OnceCell::new_with(Some(resolver)),
            server,
        }
    }
}
