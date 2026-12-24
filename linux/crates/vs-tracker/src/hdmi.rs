//! Local HDMI monitoring. Use the desktop's named sink so its volume and
//! mute controls still apply. Never resolve a missing display to "default".
use crate::{Device, Result, devices};
use serde_json::Value;
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HdmiOutput {
    pub label: String,
    pub pcm: String,
}

impl HdmiOutput {
    pub fn managed(&self) -> bool {
        self.pcm.starts_with("pipewire:")
    }

    pub(crate) fn device(&self) -> Result<Device> {
        // A screen may have been unplugged, or replaced on the same connector,
        // since the last scan. Check on the playback thread before opening ALSA.
        if !hdmi_outputs()?.contains(self) {
            return Err("HDMI display changed. Scan and choose the output again.".into());
        }
        Ok(Device { name: self.pcm.clone(), digital: false })
    }

    /// The device for a stream that stays open: it waits as little as it can.
    pub(crate) fn live_device(&self) -> Result<Device> {
        let Device { name, digital } = self.device()?;
        Ok(Device { name: quick(&name), digital })
    }
}

/// The name of the PCM with the small buffer of a stream that stays open.
fn quick(pcm: &str) -> String {
    pcm.replace("PERIOD_BYTES=16384,BUFFER_BYTES=81920", "PERIOD_BYTES=1024,BUFFER_BYTES=3072")
}

fn desktop_sinks(data: &[u8]) -> Result<Vec<HdmiOutput>> {
    let graph: Vec<Value> = serde_json::from_slice(data).map_err(|e| format!("PipeWire scan failed. {e}"))?;
    let mut displays = Vec::new();
    for object in graph {
        let info = &object["info"];
        let props = &info["props"];
        let field = |key: &str| props[key].as_str().unwrap_or_default();
        let node = field("node.name");
        if object["type"] != "PipeWire:Interface:Node"
            || field("media.class") != "Audio/Sink"
            || info["state"] == "error"
            || !(field("api.alsa.path").starts_with("hdmi:")
                || field("device.profile.name").starts_with("hdmi-")
                || node.contains(".hdmi-"))
            || node.is_empty()
            || !node.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            continue;
        }
        let label = [field("node.nick"), field("alsa.name"), field("node.description"), node]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or(node);
        displays.push(HdmiOutput {
            label: label.to_owned(),
            pcm: format!("pipewire:NODE={node},PERIOD_BYTES=16384,BUFFER_BYTES=81920"),
        });
    }
    displays.sort_by(|a, b| a.pcm.cmp(&b.pcm));
    displays.dedup_by(|a, b| a.pcm == b.pcm);
    Ok(displays)
}

pub fn hdmi_outputs() -> Result<Vec<HdmiOutput>> {
    let names = devices()?;
    if names.iter().any(|name| name == "pipewire") {
        // Run outside the UI, with a deadline even if the session manager stalls.
        let scan = Command::new("timeout").args(["2s", "pw-dump", "-N"]).output();
        match scan {
            Ok(result) if result.status.success() => {
                let outputs = desktop_sinks(&result.stdout)?;
                if !outputs.is_empty() {
                    return Ok(outputs);
                }
            }
            Ok(result) => {
                return Err(format!("Cannot scan HDMI. Check PipeWire and pw-dump ({})", result.status));
            }
            Err(e) => return Err(format!("Cannot start HDMI scan. {e}")),
        }
    }
    // Direct ALSA bypasses desktop volume. Only offer it for explicit
    // selection. ALSA can advertise unplugged ports alongside active ones.
    Ok(names
        .into_iter()
        .filter(|pcm| pcm == "hdmi" || pcm.starts_with("hdmi:"))
        .map(|pcm| HdmiOutput { label: format!("ALSA  {pcm}"), pcm })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_that_stays_open_asks_for_a_small_buffer() {
        // 128 frames of two 32-bit samples are 1024 bytes.
        assert_eq!(
            quick(
                "pipewire:NODE=alsa_output.pci-0000_05_00.1.hdmi-stereo,PERIOD_BYTES=16384,BUFFER_BYTES=81920"
            ),
            "pipewire:NODE=alsa_output.pci-0000_05_00.1.hdmi-stereo,PERIOD_BYTES=1024,BUFFER_BYTES=3072"
        );
        // A direct ALSA name has no sizes in it.
        assert_eq!(quick("hdmi:CARD=NVidia,DEV=0"), "hdmi:CARD=NVidia,DEV=0");
    }
}
