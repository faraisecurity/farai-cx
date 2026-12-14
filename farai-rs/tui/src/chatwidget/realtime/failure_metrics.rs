//! Bounded failure classification for locally owned voice sessions.
//! Each session records at most one cause, while lifecycle phase remains an independent fact.

use super::RealtimeConversationPhase;
use crate::chatwidget::ChatWidget;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RealtimeFailureCause {
    AppServerDisconnect,
    AppServerRequest,
    AudioControls,
    AudioDevices,
    AudioSession,
    Backend,
    ConnectionUnknown,
    HelperStartup,
    NegotiationTimedOut,
    LocalRequest,
    RuntimeInitialization,
    Shutdown,
    SpeechDelivery,
    Transport,
    TransportClosed,
    UnknownClose,
    VoiceInUse,
}

impl RealtimeFailureCause {
    fn as_str(self) -> &'static str {
        match self {
            Self::AppServerDisconnect => "app_server_disconnect",
            Self::AppServerRequest => "app_server_request",
            Self::AudioControls => "audio_controls",
            Self::AudioDevices => "audio_devices",
            Self::AudioSession => "audio_session",
            Self::Backend => "backend",
            Self::ConnectionUnknown => "connection_unknown",
            Self::HelperStartup => "helper_startup",
            Self::NegotiationTimedOut => "negotiation_timed_out",
            Self::LocalRequest => "local_request",
            Self::RuntimeInitialization => "runtime_initialization",
            Self::Shutdown => "shutdown",
            Self::SpeechDelivery => "speech_delivery",
            Self::Transport => "transport",
            Self::TransportClosed => "transport_closed",
            Self::UnknownClose => "unknown_close",
            Self::VoiceInUse => "voice_in_use",
        }
    }
}

impl From<farai_realtime_webrtc::ConnectionError> for RealtimeFailureCause {
    fn from(error: farai_realtime_webrtc::ConnectionError) -> Self {
        match error {
            farai_realtime_webrtc::ConnectionError::VoiceInUse => Self::VoiceInUse,
            farai_realtime_webrtc::ConnectionError::NegotiationTimedOut => {
                Self::NegotiationTimedOut
            }
            farai_realtime_webrtc::ConnectionError::Failed => Self::ConnectionUnknown,
            farai_realtime_webrtc::ConnectionError::HelperStartup => Self::HelperStartup,
            farai_realtime_webrtc::ConnectionError::RuntimeInitialization => {
                Self::RuntimeInitialization
            }
            farai_realtime_webrtc::ConnectionError::Transport => Self::Transport,
            farai_realtime_webrtc::ConnectionError::AudioDevices => Self::AudioDevices,
            farai_realtime_webrtc::ConnectionError::AudioControls => Self::AudioControls,
            farai_realtime_webrtc::ConnectionError::AudioSession => Self::AudioSession,
            farai_realtime_webrtc::ConnectionError::Shutdown => Self::Shutdown,
        }
    }
}

impl ChatWidget {
    pub(crate) fn record_realtime_failure(&mut self, cause: RealtimeFailureCause) {
        if self.realtime_conversation.phase == RealtimeConversationPhase::Inactive
            || self.realtime_conversation.failure_recorded
        {
            return;
        }
        self.realtime_conversation.failure_recorded = true;
        let phase = match self.realtime_conversation.phase {
            RealtimeConversationPhase::Inactive => "inactive",
            RealtimeConversationPhase::Starting => "starting",
            RealtimeConversationPhase::Active => "active",
            RealtimeConversationPhase::Stopping => "stopping",
        };
        self.session_telemetry.counter(
            "farai.voice.session.failure",
            /*inc*/ 1,
            &[("cause", cause.as_str()), ("phase", phase)],
        );
    }
}
