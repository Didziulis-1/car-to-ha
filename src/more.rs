// SPDX-License-Identifier: GPL-3.0-only
//! The rest of what AppSettingLib.dll keeps and gives as a number: what else is set, for the car, the navigation, the radio and the
//! sound, and how the car is equipped. Only its Get functions are called. What the numbers mean is not known. They go to Home Assistant
//! and to the log, not on the screen. Left out are those that would tell who somebody is: names, accounts, the VIN.
//!
//! They come after src/choices.rs has gone well, and each of the two has its own count of the starts that went wrong.

use alloc::{format, string::String, vec::Vec};
use core::cell::RefCell;

use crate::{choices, telemetry::now, unit};

extern "C" {
    fn ihu_x_settings_find(name: *const u8) -> *mut core::ffi::c_void;
    fn ihu_x_settings_ask(functions: *const *mut core::ffi::c_void, n: i32, out: *mut u32);
    fn ihu_x_system_ask(functions: *const *mut core::ffi::c_void, n: i32, out: *mut u32) -> i32;
}

/// As the library names them, without the "Get". Behind the colon is what it gives, if not a byte: F 16 bits, N yes or no, H 32 bits.
const SETTINGS: &str = "ACCCurveSpeedAdaptationMode ACCCurveSpeedAdaptationSetting ACCSpeedLimitAdaptationSetting AccTimeGapRestrictedSettings ActiveHighBeamSetting \
    AdditionalDownloadMessageHeader AlertNotificationSound AudibleLockingFeedbackSetting AudioDefaultLanguage AutoLightTransitionSetting AutoRearWipingSettings \
    AutoUpdateFavoriteRegion AutomaticActivation:N AutomaticTrailerLampCheckSetting AuxiliaryHighBeamSettings AvoidCarTrainStatus AvoidCongestionChargingZoneStatus \
    AvoidCountryBorderStatus AvoidFerryStatus AvoidMotorwaysStatus AvoidTollRoadsStatus AvoidTunnelStatus BTAMuteStatus BendingLightSetting BufferSize ClockFormat \
    CollisionAvoidanceSensitivityLevelSettings CorneringLampSetting CurveSpeedWarningActivationSettings CurveSpeedWarningSensitivitySettings \
    CurveSpeedWarningSoundSettings CurveWarning CustomisedAudioStatus DLAndDLPlusStatus DLNAFunctionStatus DMROperationStatus DSRCUplink DateFormatW DefaultRouteType \
    DistanceAlertSettings DistanceShortUnit DriverDisplayBackGroundSettings DriverDisplaySkinSettings DriverImpairmentMonitorActivationSettings \
    DriverImpairmentMonitorExtraStimuliSettings DriverImpairmentMonitorRestStopGuideSettings EPBAutoApplySetting EPBEngineStallApplySetting ESCSportModeSettings \
    ETCInterruptionDisplay ETCVoiceGuidance ETCWarningMessageDisplay ETCWarningVoiceMessage ExteriorAndInteriorMirrorAutoDimmingSettings ExteriorMirrorFoldingLeftSetting \
    ExteriorMirrorFoldingRightSetting ExteriorMirrorTiltingSetting Favorites Friends GracenoteDatabaseLookupStatus GracenoteOnlineDatabaseLookupStatus HeaterSyncSetting \
    InterruptOfVICSGraphicMessage InterruptOfVICSTextMessage JPTraffic LandmarkGuidance LaneDepartureWarningFunctionStatusSettings LaneDepartureWarningModeStatusSettings \
    LaneKeepingAidFunctionStatusSettings LaneKeepingAidModeStatusSettings LaneKeepingAidWarningModeSettings Language LevellingControlSetting LocaleCharcodeType \
    MTPLastSource:H MapAvailable MapDimension MapHeading MapMarket MapMode MergingPointGuidance MessageHeaderInformation MessageSignalStatusSetting MusicAlert NightMode \
    NotificationCSD NotificationDIM PMDataSharing PMSubSwitchAPPS POIAlongRouteAutomatically PSNFreezeSetting ParrotModeInformation:N PointOfInterest PressureUnit \
    RadioiTunesTagging RailroadCrossingGuidance RainSensorMemorySettings RearViewAutomaticActivation:N RerouteWhenTraffic RestrictedProfileStatus RingSignal \
    RoadFrictionInformationActivationSettings RoadFrictionInformationWarningSoundSettings RouteLearningStatus RouteOulineDetailLevel RunningBoardIlluminationSetting \
    Safetycameras SelectCategoryDisplay:F SelectCategorySymbolCode:F ShowAlternativeRoutes ShowArrivalTimeAs ShowCongestionInfo ShowFreeFlowInfo ShowPositionAs \
    ShowRadioText ShowTrafficEventsStatus ShowTrafficFlowStatus ShowUrbanHighwayMap ShowVICSTrafficEvents SiriusiTunesTagging SkinSelectedItem SlideShowStatus \
    SortChannelList SortServicesStatus SortationOfLivingband SpeedAlertFiveForRestrictedSettings:F SpeedAlertFourForRestrictedSettings:F \
    SpeedAlertOneForRestrictedSettings:F SpeedAlertSixForRestrictedSettings:F SpeedAlertThreeForRestrictedSettings:F SpeedAlertTwoForRestrictedSettings:F \
    SpeedCameraAudioWarningSettings SpeedCameraInformationSettings SpeedLimitRestrictedSettings SportsAlert StatusOfParking SubtitleDefaultLanguage SubtitleDefaultStatus \
    TSISpeedAlertSettings TTSGenderType TTSSpeechRate TowbarGuideline:N TrafficHistoryPattern TrafficJump TrafficSignInformationSettings TrajectoryGuideline:N \
    TripleTurnSignalSetting USBLastSource:H UpdateFlag UseRTTI VICSMessageAutoReadOut VICSTrafficArrowIconDisplay VICSVoiceGuidance VisibleLockingFeedbackSetting \
    VisibleUnlockingFeedbackSetting VoiceFeedback VoiceGuidance VoiceGuidanceLevel VolumeLimitRestrictedSettings VolumeUnit Weather";
const EQUIPMENT: &str = "SelectiveCatalyticReduction ActiveHighBeam ActiveNoiseControl ActiveSuspension AdjustableSpeedLimiter AirQualitySystem AirSuspension Alcolock AudibleLockingFeedback \
    AutomaticLockingBySpeed AuxiliaryLights BendingLightHeadlamp BlindSpotInformationSystem CenterConsoleSwitchModule CentralLockType ChassisType CollisionMitigWarnRear \
    CollisionMitigationSupportFront CombinedInstrument ConnectNavigationMode ConnectedServiceBooking Connectivity CorneringLight CruiseControl CurveSpeedSupport \
    CushionExtension DSRCUnit DigitalRadioReceiver DistanceAlert DriveMode DriverImpairmentMonitor DualMediaVICSAntenna EasyIngressEgress ElectricDriveline \
    ElectronicHorizon Engine EngineStartStop ExteriorLightLogic ExteriorSoundOnOffStatus ForeignComponentDetection FrequencyBandStep FrontSeatVentilation Fuel \
    FuelOperatedAdditionalHeater FuelTankVolume Gearbox GearboxType GlobalNavigationSATSystem HeadUpDisplay HeadrestSecondRowFolding HeadrestsFront HeatedFrontSeats \
    HeatedRearSeat HeatedSteeringWheel HeatedWindscreen HeaterType HillDescentControl HvacRear HvacVariants IHULevel InclinationSensor IndirectTPMSSystem \
    InteriorIllumination InteriorMotionSensor IonicInternalAirCleaner KeylessEntry LaneKeepingAid LanguageRegion LumbarSupport MarketTelephoneNetwork MassageFrontSeat \
    MaxVehicleSpeedLimitation MediaPlayer Messaging MicrophoneSetup MirrorLink NightVision OwnersManual ParkingAssistance ParkingCamera ParkingClimateLevel PassiveArming \
    PolestarLevel PowerAdjustableSideSuport PowerFoldAndRiseThirdRow PowerSeats PowerSteeringPersonalisation PreClean PrivateLockingLuggageComp PropulsionType \
    PtcInFrontHvac RadioAmpAndSpeakerSystem RearSeatEntertainment RearSeatVentilation RearViewMirrorType RearViewMirrorsOuter RearWindowWiper RegionIfDvd \
    RemoteControlOfPassengerSeatFunctions RemoteMonitoringSystem RestrictedKeyFunction RoadAndTrafficInfo RoadDepartPreventionFunction RoadFrictionInformation \
    RoadSignInformation RoofHatch RunningboardAccessories ScreenThemesOrSkins Seats ShiftByWire SimCardForConnectivity Speech SpeechLanguage SteeringWheelPosition \
    Subwoofer SunCurtainRearWindow SystemLanguage TPMSMenuFunctionInIHU TelematicModule TouristLight TrafficJamAssist TrailerModuleAftermarket TrailerStabilityAssist \
    TransmissionDriveline TripComputerAndStatistics TvTuner TwoStepUnlocking TyrePressureMonitoringSystem TyreRollingCircumference UnitSettings VehicleType VideoAllowed \
    VisibleLockingUnlocking WLANWorkshopMode WiFiFrequencyBand WiFiFunctionalityControl WirelessPhoneCharger";

struct Kind { what: &'static str, names: &'static str, class: &'static str, tries: &'static str, every: u32 }
const KINDS: [Kind; 2] = [
    Kind { what: "settings", names: SETTINGS, class: "APS_UserDataSetting", tries: "more-tries.txt", every: 60_000 },
    Kind { what: "equipment", names: EQUIPMENT, class: "APS_SharedMemoryCarConfigGetter", tries: "equipment-tries.txt", every: u32::MAX }, // it does not change
];
const AFTER_MS: u32 = 5000;
const WELL_MS: u32 = 5000;

struct One { stage: u8, began: u32, looked: u32, functions: Vec<*mut core::ffi::c_void>, json: String, lines: u32 }
struct Shared(RefCell<(u32, [One; 2])>);
unsafe impl Sync for Shared {} // the GUI thread only
const NONE: One = One { stage: 0, began: 0, looked: 0, functions: Vec::new(), json: String::new(), lines: 0 };
static STATE: Shared = Shared(RefCell::new((0, [NONE; 2])));

/// "name":number, with a comma between them; empty: none yet. 0 is what else is set, 1 the equipment.
pub fn json(which: usize) -> String { STATE.0.borrow().1[which].json.clone() }

fn parts(name: &str) -> (&str, char) { name.split_once(':').map_or((name, 'E'), |(n, t)| (n, t.chars().next().unwrap_or('E'))) }
/// "RainSensorMemorySettings" is rain_sensor_memory_settings.
fn key(name: &str) -> String {
    let b = name.as_bytes();
    let mut s = String::new();
    for (i, c) in b.iter().enumerate() {
        let new = c.is_ascii_uppercase() && i > 0 && (!b[i - 1].is_ascii_uppercase() || b.get(i + 1).is_some_and(u8::is_ascii_lowercase));
        if new && b[i - 1] != b'_' { s.push('_') }
        s.push(c.to_ascii_lowercase() as char);
    }
    s
}
/// What comes above the byte, or the 16 bits, is rubbish.
fn number(raw: u32, kind: char) -> i32 { match kind { 'H' => raw as i32, 'F' => raw as i16 as i32, _ => (raw & 0xFF) as i32 } }

/// Call on every beat.
pub fn beat(log: &dyn Fn(&str)) {
    if !choices::well() { return }
    let (since, all) = &mut *STATE.0.borrow_mut();
    let t = now();
    if *since == 0 { *since = t.max(1) }
    for i in 0..KINDS.len() {
        // one after the other, so that the log tells which one it was, should the app end
        if i > 0 && all[i - 1].stage < 2 { return }
        let (k, s) = (&KINDS[i], &mut all[i]);
        if s.stage == 0 {
            if t.wrapping_sub(*since) < AFTER_MS { return }
            let version = env!("CARGO_PKG_VERSION");
            let tries = [2, 1].into_iter().find(|n| unit::read(k.tries).is_some_and(|b| b == format!("{version} {n}").as_bytes())).unwrap_or(0);
            s.stage = 3;
            if tries == 2 { log(&format!("[more] {}: left out, it did not go well twice", k.what)); continue }
            unit::write(k.tries, format!("{version} {}", tries + 1).as_bytes());
            log(&format!("[more] {}: asks", k.what)); // the last line, should it end the app
            s.functions = k.names.split_ascii_whitespace().map(|n| {
                let (n, kind) = parts(n);
                // one of them has lost its t in the library itself
                let get = if n.starts_with("Selective") { "Ge" } else { "Get" };
                let name = format!("?{get}{n}@{}@@QAA{}XZ\0", k.class, match kind { 'N' => "_N", 'F' => "F", 'H' => "H", _ => "E" });
                unsafe { ihu_x_settings_find(name.as_ptr()) }
            }).collect();
            let has = s.functions.iter().filter(|f| !f.is_null()).count();
            log(&format!("[more] {}: the unit has {has} of {}", k.what, s.functions.len()));
            if has == 0 { unit::write(k.tries, b"none"); continue }
            (s.stage, s.began, s.looked) = (1, t, 0);
        }
        if s.stage == 1 && !s.json.is_empty() && t.wrapping_sub(s.began) >= WELL_MS {
            unit::write(k.tries, b"well");
            log(&format!("[more] {}: goes well", k.what));
            s.stage = 2;
        }
        if s.stage == 3 || s.looked != 0 && (k.every == u32::MAX || t.wrapping_sub(s.looked) < k.every) { continue }
        s.looked = t.max(1);
        let mut out = alloc::vec![0u32; s.functions.len()];
        let n = out.len() as i32;
        if i == 0 { unsafe { ihu_x_settings_ask(s.functions.as_ptr(), n, out.as_mut_ptr()) } }
        else if unsafe { ihu_x_system_ask(s.functions.as_ptr(), n, out.as_mut_ptr()) } != 1 { log("[more] this unit does not have what it needs"); unit::write(k.tries, b"none"); s.stage = 3; continue }
        let all: Vec<String> = k.names.split_ascii_whitespace().zip(&out).zip(&s.functions).filter(|(_, f)| !f.is_null())
            .map(|((n, raw), _)| { let (n, kind) = parts(n); format!("\"{}\":{}", key(n), number(*raw, kind)) }).collect();
        if s.lines < 200 {
            // the first time all of them, and then what is another one
            let old: Vec<&str> = s.json.split(',').collect();
            let changed: Vec<&str> = all.iter().map(String::as_str).enumerate().filter(|(j, a)| old.get(*j) != Some(a)).map(|(_, a)| a).collect();
            for some in changed.chunks(12) { s.lines += 1; log(&format!("[more] {}: {}", k.what, some.join(" "))) }
        }
        s.json = all.join(",");
    }
}
