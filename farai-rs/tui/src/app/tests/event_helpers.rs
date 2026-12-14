use super::*;
use farai_app_server_client::AppServerEvent;
use farai_app_server_protocol::ServerNotification;

fn drain_active_thread_events(app: &mut App) {
    while let Some(event) = app.pop_active_thread_event() {
        app.handle_thread_event_now(event);
    }
}

pub(in crate::app) async fn wait_for_turn_completed(
    app: &mut App,
    app_server: &mut AppServerSession,
    thread_id: ThreadId,
) {
    loop {
        let event = tokio::time::timeout(
            std::time::Duration::from_secs(/*secs*/ 5),
            app_server.next_event(),
        )
        .await
        .expect("app-server should emit a turn/completed event")
        .expect("app-server event stream should remain open");
        let completed = matches!(
            &event.event,
            AppServerEvent::ServerNotification(notification)
                if matches!(
                    notification.as_ref(),
                    ServerNotification::TurnCompleted(notification)
                        if notification.thread_id == thread_id.to_string()
                )
        );
        app.handle_backend_event(app_server, event).await;
        drain_active_thread_events(app);
        if completed {
            return;
        }
    }
}
