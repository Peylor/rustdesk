use super::{CodecInfo, HwCodecConfig, CONFIG, CONFIG_SET_BY_IPC};
use crate::{
    codec::enable_vram_option,
    vram::{VRamDecoder, VRamEncoder},
    AdapterDevice, CodecFormat,
};
use base::config::keys::{OPTION_ALLOW_D3D_RENDER, OPTION_ENABLE_HWCODEC};
use hbb_common::config::{OVERWRITE_LOCAL_SETTINGS, OVERWRITE_SETTINGS};
use hwcodec::{
    common::{DataFormat, Driver},
    vram::{DecodeContext, FeatureContext},
};
use std::{collections::HashMap, mem};

struct RestoreConfig {
    config: Option<HwCodecConfig>,
    set_by_ipc: bool,
    options: HashMap<String, String>,
    local_options: HashMap<String, String>,
}

impl Drop for RestoreConfig {
    fn drop(&mut self) {
        *CONFIG.lock().unwrap() = self.config.take();
        *CONFIG_SET_BY_IPC.lock().unwrap() = self.set_by_ipc;
        *OVERWRITE_SETTINGS.write().unwrap() = mem::take(&mut self.options);
        *OVERWRITE_LOCAL_SETTINGS.write().unwrap() = mem::take(&mut self.local_options);
    }
}

fn add_backend(config: &mut HwCodecConfig, driver: Driver, vendor: Driver, format: DataFormat) {
    let luid = match vendor {
        Driver::NV => 1,
        Driver::MFX => 2,
        Driver::AMF => 3,
        _ => unreachable!(),
    };
    config.vram_encode.push(FeatureContext {
        driver: driver.clone(),
        vendor: vendor.clone(),
        luid,
        data_format: format,
    });
    config.vram_decode.push(DecodeContext {
        device: None,
        driver,
        vendor,
        luid,
        data_format: format,
    });
}

#[test]
fn cached_sdk_entries_are_ignored_before_check_completes() {
    let _restore = RestoreConfig {
        config: CONFIG.lock().unwrap().take(),
        set_by_ipc: mem::replace(&mut *CONFIG_SET_BY_IPC.lock().unwrap(), false),
        options: mem::take(&mut *OVERWRITE_SETTINGS.write().unwrap()),
        local_options: mem::take(&mut *OVERWRITE_LOCAL_SETTINGS.write().unwrap()),
    };
    OVERWRITE_SETTINGS
        .write()
        .unwrap()
        .insert(OPTION_ENABLE_HWCODEC.into(), "Y".into());
    OVERWRITE_LOCAL_SETTINGS
        .write()
        .unwrap()
        .insert(OPTION_ALLOW_D3D_RENDER.into(), "Y".into());
    assert!(enable_vram_option(false));

    let formats = [
        (CodecFormat::H264, DataFormat::H264),
        (CodecFormat::H265, DataFormat::H265),
    ];
    let mut cached = HwCodecConfig::default();
    for (_, format) in formats {
        // A RAM fallback keeps this selection test independent of attached displays.
        cached.ram_encode.push(CodecInfo {
            format,
            ..Default::default()
        });
        for vendor in [Driver::NV, Driver::MFX, Driver::AMF] {
            add_backend(&mut cached, vendor.clone(), vendor, format);
        }
    }
    *CONFIG.lock().unwrap() = Some(cached.clone());
    assert!(!HwCodecConfig::already_set());
    for (format, _) in formats {
        assert!(VRamEncoder::available(format).is_empty());
        for luid in 1..=3 {
            assert!(VRamDecoder::try_get(format, Some(luid)).is_none());
        }
    }
    assert_eq!(
        VRamDecoder::possible_available_without_check(),
        (false, false)
    );

    for (index, &(format, data_format)) in formats.iter().enumerate() {
        for vendor in [Driver::NV, Driver::MFX, Driver::AMF] {
            add_backend(&mut cached, Driver::FFMPEG, vendor, data_format);
        }
        *CONFIG.lock().unwrap() = Some(cached.clone());
        let encoders = VRamEncoder::available(format);
        assert_eq!(encoders.len(), 3);
        for encoder in encoders {
            assert_eq!(encoder.driver, Driver::FFMPEG);
            let device = AdapterDevice {
                luid: encoder.luid,
                ..Default::default()
            };
            assert_eq!(VRamEncoder::try_get(&device, format), Some(encoder.clone()));
            let decoder = VRamDecoder::try_get(format, Some(encoder.luid)).unwrap();
            assert_eq!(decoder.driver, Driver::FFMPEG);
            assert_eq!(decoder.vendor, encoder.vendor);
            assert_eq!(decoder.data_format, data_format);
        }
        assert!(VRamDecoder::available(format, Some(99)).is_empty());
        assert!(VRamDecoder::available(format, None).is_empty());
        assert_eq!(
            VRamDecoder::possible_available_without_check(),
            (true, index == 1)
        );
    }
    assert!(!HwCodecConfig::already_set());
    assert_eq!(
        HwCodecConfig::get().vram_encode.len(),
        cached.vram_encode.len()
    );
}

#[test]
fn stale_vram_luid_matcher_and_per_service_isolation() {
    use super::cached_vram_luids_match_live_displays;

    // Empty cached or empty live list is treated as inconclusive (do not clobber).
    assert!(cached_vram_luids_match_live_displays(&[], &[67688]));
    let stale = vec![
        FeatureContext {
            driver: Driver::FFMPEG,
            vendor: Driver::NV,
            luid: 68395,
            data_format: DataFormat::H265,
        },
        FeatureContext {
            driver: Driver::FFMPEG,
            vendor: Driver::AMF,
            luid: 74192,
            data_format: DataFormat::H265,
        },
    ];
    assert!(cached_vram_luids_match_live_displays(&stale, &[]));
    // Boot-ephemeral LUID mismatch after reboot must be detected.
    assert!(!cached_vram_luids_match_live_displays(&stale, &[67688]));
    // Matching live adapter LUID passes.
    assert!(cached_vram_luids_match_live_displays(&stale, &[74192]));

    // Per-service isolation: fallback/not_use on monitor1 must not block monitor0.
    let _restore = RestoreConfig {
        config: CONFIG.lock().unwrap().take(),
        set_by_ipc: mem::replace(&mut *CONFIG_SET_BY_IPC.lock().unwrap(), false),
        options: mem::take(&mut *OVERWRITE_SETTINGS.write().unwrap()),
        local_options: mem::take(&mut *OVERWRITE_LOCAL_SETTINGS.write().unwrap()),
    };
    OVERWRITE_SETTINGS
        .write()
        .unwrap()
        .insert(OPTION_ENABLE_HWCODEC.into(), "Y".into());
    let mut cfg = HwCodecConfig::default();
    cfg.ram_encode.push(CodecInfo {
        format: DataFormat::H265,
        ..Default::default()
    });
    add_backend(&mut cfg, Driver::FFMPEG, Driver::NV, DataFormat::H265);
    *CONFIG.lock().unwrap() = Some(cfg);

    let dev = AdapterDevice {
        luid: 1,
        ..Default::default()
    };
    VRamEncoder::set_fallback_gdi("monitor1_test".to_owned(), true);
    assert!(VRamEncoder::try_get_for_service(&dev, CodecFormat::H265, Some("monitor1_test")).is_none());
    assert!(VRamEncoder::try_get_for_service(&dev, CodecFormat::H265, Some("monitor0_test")).is_some());
    VRamEncoder::set_fallback_gdi("monitor1_test".to_owned(), false);

    VRamEncoder::set_not_use("monitor1_test".to_owned(), true);
    assert!(VRamEncoder::try_get_for_service(&dev, CodecFormat::H265, Some("monitor1_test")).is_none());
    assert!(VRamEncoder::try_get_for_service(&dev, CodecFormat::H265, Some("monitor0_test")).is_some());
    VRamEncoder::set_not_use("monitor1_test".to_owned(), false);

    // Cold-boot race guard: an in-flight probe (CHECK_IN_PROGRESS=true) must NOT consume
    // REPROBED_MISSING_LUIDS so a later retry remains possible if the boot probe timed out.
    {
        use std::sync::atomic::Ordering;
        struct ProbeFlagGuard {
            prev_in_prog: bool,
            prev_spawned: bool,
        }
        impl Drop for ProbeFlagGuard {
            fn drop(&mut self) {
                super::CHECK_SPAWNED_ONCE.store(self.prev_spawned, Ordering::Release);
                super::CHECK_IN_PROGRESS.store(self.prev_in_prog, Ordering::Release);
            }
        }
        // Set CHECK_IN_PROGRESS first and restore it last so concurrent callers never observe
        // CHECK_SPAWNED_ONCE=true && CHECK_IN_PROGRESS=false.
        let prev_in_prog = super::CHECK_IN_PROGRESS.swap(true, Ordering::AcqRel);
        let prev_spawned = super::CHECK_SPAWNED_ONCE.swap(true, Ordering::AcqRel);
        let _flag_guard = ProbeFlagGuard {
            prev_in_prog,
            prev_spawned,
        };
        super::REPROBED_MISSING_LUIDS.lock().unwrap().remove(&99999);
        super::trigger_stale_luid_reprobe(99999, &[68395]);
        assert!(
            !super::REPROBED_MISSING_LUIDS.lock().unwrap().contains(&99999),
            "in-flight probe must not burn the one-shot reprobe slot"
        );
    }

    // Malformed / truncated JSON payload must not clobber existing live config.
    let before_len = HwCodecConfig::get().vram_encode.len();
    HwCodecConfig::set("not-valid-json{".to_owned());
    assert_eq!(HwCodecConfig::get().vram_encode.len(), before_len);
    assert!(!HwCodecConfig::already_set());
}
