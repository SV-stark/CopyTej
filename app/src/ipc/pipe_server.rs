#![cfg(windows)]

use crate::engine::queue::{QueueManager, TransferEvent};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::net::windows::named_pipe::ServerOptions;

pub const MAX_PIPE_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipeJobSpec {
    pub src_paths: Vec<String>,
    pub dest_dir: String,
    pub is_move: bool,
}

pub fn parse_pipe_payload(bytes: &[u8]) -> Option<PipeJobSpec> {
    if bytes.len() > MAX_PIPE_PAYLOAD_BYTES {
        return None;
    }
    serde_json::from_slice::<PipeJobSpec>(bytes).ok()
}

pub fn start_pipe_server(queue_manager: Arc<QueueManager>, rt_handle: tokio::runtime::Handle) {
    let spawn_handle = rt_handle.clone();
    rt_handle.spawn(async move {
        let pipe_name = r"\\.\pipe\CopyTej";
        let mut first = true;

        loop {
            let server_result = ServerOptions::new()
                .first_pipe_instance(first)
                .create(pipe_name);

            let mut server = match server_result {
                Ok(s) => s,
                Err(e) => {
                    tracing::error!("Failed to create named pipe server: {}", e);
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };

            first = false;

            // Wait for client to connect
            if server.connect().await.is_ok() {
                let q_manager = Arc::clone(&queue_manager);
                spawn_handle.spawn(async move {
                    let mut buffer = Vec::new();
                    let mut temp_buf = [0u8; 4096];

                    loop {
                        match server.read(&mut temp_buf).await {
                            Ok(0) => break,
                            Ok(n) => {
                                if buffer.len() + n > MAX_PIPE_PAYLOAD_BYTES {
                                    tracing::warn!(
                                        "Named pipe payload exceeded 1 MiB limit; dropping connection"
                                    );
                                    return;
                                }
                                buffer.extend_from_slice(&temp_buf[..n]);
                            }
                            Err(_) => break,
                        }
                    }

                    if let Some(job_spec) = parse_pipe_payload(&buffer) {
                        tracing::info!("Received job from named pipe: {:?}", job_spec);
                        if job_spec.dest_dir.is_empty() {
                            q_manager.emit_event(TransferEvent::ConfigureNew {
                                src_paths: job_spec.src_paths,
                                is_move: job_spec.is_move,
                            });
                        } else if let Err(e) = q_manager
                            .add_job(job_spec.src_paths, job_spec.dest_dir, job_spec.is_move)
                            .await
                        {
                            tracing::error!("Failed to enqueue job from named pipe: {}", e);
                        }
                    }
                });
            }
        }
    });
}

pub async fn try_send_to_pipe(spec: PipeJobSpec) -> bool {
    use tokio::io::AsyncWriteExt;
    use tokio::net::windows::named_pipe::ClientOptions;

    let pipe_name = r"\\.\pipe\CopyTej";
    let Ok(payload) = serde_json::to_vec(&spec) else {
        return false;
    };

    for attempt in 0..5 {
        match ClientOptions::new().open(pipe_name) {
            Ok(mut client) => {
                if client.write_all(&payload).await.is_ok() {
                    let _ = client.flush().await;
                    return true;
                }
                return false;
            }
            Err(e) if e.raw_os_error() == Some(231) && attempt < 4 => {
                // ERROR_PIPE_BUSY: wait briefly for server to cycle next pipe instance
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(_) => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_pipe_payload_valid() {
        let spec = PipeJobSpec {
            src_paths: vec![r"C:\foo\bar.txt".to_string()],
            dest_dir: r"D:\dest".to_string(),
            is_move: true,
        };
        let json = serde_json::to_vec(&spec).unwrap();
        let parsed = parse_pipe_payload(&json).expect("valid payload should parse");
        assert_eq!(parsed.src_paths, spec.src_paths);
        assert_eq!(parsed.dest_dir, spec.dest_dir);
        assert!(parsed.is_move);
    }

    #[test]
    fn test_parse_pipe_payload_rejects_oversized() {
        let oversized = vec![b' '; MAX_PIPE_PAYLOAD_BYTES + 1];
        assert!(parse_pipe_payload(&oversized).is_none());
    }
}
