//! Trimmed realistic control-spec transcripts exercise framing, events and the shared state.

use std::time::Duration;

use tcp_tor::control::{CircuitState, TorEvent, codec::ControlCodec, parse_event};

#[tokio::test]
async fn recorded_circuit_stream_lifecycle() -> Result<(), Box<dyn std::error::Error>> {
    let input = include_str!("fixtures/control-events.txt").replace('\n', "\r\n");
    let mut codec = ControlCodec::new(input.as_bytes(), Duration::from_secs(1));
    let mut state = CircuitState::default();
    for line in 0..12 {
        let event = parse_event(&codec.read_message().await?)?;
        state.apply(&event);
        if line == 4 {
            assert_eq!(state.circuits["17"].streams, 1);
            assert_eq!(state.streams["42"].circuit_id, "17");
        }
        if matches!(event, TorEvent::StreamBandwidth { .. }) {
            assert_eq!(state.streams["42"].bytes_read, 1000);
            assert_eq!(state.circuits["17"].bytes_written, 512);
        }
    }
    assert!(state.circuits.is_empty());
    assert!(state.streams.is_empty());
    Ok(())
}
