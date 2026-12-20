use windows::core::GUID;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eCommunications, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

/// Applies an absolute mute state to the default communications microphone.
/// Returns Some(resulting state) on success.
pub fn set_mute(muted: bool) -> Option<bool> {
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eCapture, eCommunications).ok()?;
        let endpoint: IAudioEndpointVolume = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()?;
        endpoint.SetMute(muted, &GUID::zeroed()).ok()?;
        let after = endpoint.GetMute().ok()?;
        Some(after.as_bool())
    }
}

