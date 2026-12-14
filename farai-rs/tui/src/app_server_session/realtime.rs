//! App-server signaling for TUI-owned realtime WebRTC sessions.

use super::AppServerSession;
use color_eyre::eyre::Result;
use color_eyre::eyre::WrapErr;
use farai_app_server_protocol::ClientRequest;
use farai_app_server_protocol::ThreadRealtimeAppendSpeechParams;
use farai_app_server_protocol::ThreadRealtimeAppendSpeechResponse;
use farai_app_server_protocol::ThreadRealtimeStartParams;
use farai_app_server_protocol::ThreadRealtimeStartResponse;
use farai_app_server_protocol::ThreadRealtimeStartTransport;
use farai_app_server_protocol::ThreadRealtimeStopParams;
use farai_app_server_protocol::ThreadRealtimeStopResponse;
use farai_protocol::ThreadId;
use farai_protocol::protocol::RealtimeConversationVersion;
use farai_protocol::protocol::RealtimeOutputModality;
use uuid::Uuid;

impl AppServerSession {
    pub(crate) async fn thread_realtime_start(
        &mut self,
        thread_id: ThreadId,
        offer_sdp: String,
        voice_session_id: Uuid,
    ) -> Result<()> {
        let request_id = self.next_request_id();
        let _: ThreadRealtimeStartResponse = self
            .request_handle
            .request_typed(ClientRequest::ThreadRealtimeStart {
                request_id,
                params: ThreadRealtimeStartParams {
                    thread_id: thread_id.to_string(),
                    client_managed_handoffs: Some(true),
                    delegation_ack_filler: None,
                    flush_transcript_tail_on_session_end: None,
                    farai_responses_as_items: None,
                    farai_response_item_prefix: None,
                    farai_response_handoff_mode: None,
                    backend_reasoning_status: false,
                    farai_response_handoff_channel_prefixes: None,
                    model: None,
                    output_modality: RealtimeOutputModality::Audio,
                    include_startup_context: Some(false),
                    initial_items: None,
                    realtime_start_instructions: None,
                    realtime_end_instructions: None,
                    prompt: None,
                    realtime_session_id: None,
                    voice_session_id: Some(voice_session_id.to_string()),
                    transport: Some(ThreadRealtimeStartTransport::Webrtc {
                        // The harness owns provider negotiation and returns the answer by notification.
                        sdp: offer_sdp,
                    }),
                    version: Some(RealtimeConversationVersion::V3),
                },
            })
            .await
            .wrap_err("thread/realtime/start failed in TUI")?;
        Ok(())
    }

    pub(crate) async fn thread_realtime_stop(&mut self, thread_id: ThreadId) -> Result<()> {
        let request_id = self.next_request_id();
        let _: ThreadRealtimeStopResponse = self
            .request_handle
            .request_typed(ClientRequest::ThreadRealtimeStop {
                request_id,
                params: ThreadRealtimeStopParams {
                    thread_id: thread_id.to_string(),
                },
            })
            .await
            .wrap_err("thread/realtime/stop failed in TUI")?;
        Ok(())
    }

    pub(crate) async fn thread_realtime_append_speech(
        &mut self,
        thread_id: ThreadId,
        text: String,
    ) -> Result<()> {
        let request_id = self.next_request_id();
        let _: ThreadRealtimeAppendSpeechResponse = self
            .request_handle
            .request_typed(ClientRequest::ThreadRealtimeAppendSpeech {
                request_id,
                params: ThreadRealtimeAppendSpeechParams {
                    thread_id: thread_id.to_string(),
                    text,
                },
            })
            .await
            .wrap_err("thread/realtime/appendSpeech failed in TUI")?;
        Ok(())
    }
}
