use evdev_rs::enums::*;
use evdev_rs::*;
use std::fs::File;
use std::os::unix::io::AsRawFd;

#[test]
fn context_create() {
    assert!(UninitDevice::new().is_some());
}

#[test]
#[ignore = "opens a real input device"]
fn context_create_with_file() {
    let f = File::open("/dev/input/event0").unwrap();
    let _d = Device::new_from_file(f).unwrap();
}

#[test]
#[ignore = "opens a real input device"]
fn context_set_file() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();
    let _device = d.set_file(f).unwrap();
}

#[test]
#[ignore = "opens a real input device"]
fn context_change_file() {
    let d = UninitDevice::new().unwrap();
    let f1 = File::open("/dev/input/event0").unwrap();
    let f2 = File::open("/dev/input/event0").unwrap();
    let f2_fd = f2.as_raw_fd();

    let mut d = d.set_file(f1).unwrap();
    d.change_file(f2).unwrap();

    assert_eq!(d.file().as_ref().unwrap().as_raw_fd(), f2_fd);
}

#[test]
#[ignore = "opens a real input device"]
fn context_grab() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();

    let mut d = d.set_file(f).unwrap();
    d.grab(GrabMode::Grab).unwrap();
    d.grab(GrabMode::Ungrab).unwrap();
}

#[test]
fn device_get_name() {
    let mut d = UninitDevice::new().unwrap();

    d.set_name("hello").unwrap();
    assert_eq!(d.name().unwrap(), "hello");
}

#[test]
fn device_get_uniq() {
    let mut d = UninitDevice::new().unwrap();

    d.set_uniq("test").unwrap();
    assert_eq!(d.uniq().unwrap(), "test");
}

#[test]
fn device_get_phys() {
    let mut d = UninitDevice::new().unwrap();

    d.set_phys("test").unwrap();
    assert_eq!(d.phys().unwrap(), "test");
}

#[test]
fn device_get_product_id() {
    let mut d = UninitDevice::new().unwrap();

    d.set_product_id(5);
    assert_eq!(d.product_id(), 5);
}

#[test]
fn device_get_vendor_id() {
    let mut d = UninitDevice::new().unwrap();

    d.set_vendor_id(5);
    assert_eq!(d.vendor_id(), 5);
}

#[test]
fn device_get_bustype() {
    let mut d = UninitDevice::new().unwrap();

    d.set_bustype(5);
    assert_eq!(d.bustype(), 5);
}

#[test]
fn device_get_version() {
    let mut d = UninitDevice::new().unwrap();

    d.set_version(5);
    assert_eq!(d.version(), 5);
}

#[test]
#[ignore = "opens a real input device"]
fn device_get_absinfo() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();

    let d = d.set_file(f).unwrap();
    for code in EventCode::EV_SYN(EV_SYN::SYN_REPORT).iter() {
        let absinfo: Option<AbsInfo> = d.abs_info(&code);

        match absinfo {
            None => ..,
            Some(_a) => ..,
        };
    }
}

#[test]
#[ignore = "opens a real input device"]
fn device_has_property() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();

    let d = d.set_file(f).unwrap();
    for prop in InputProp::INPUT_PROP_POINTER.iter() {
        if d.has(&prop) {
            panic!("Prop {} is set, shouldn't be", prop);
        }
    }
}

#[test]
#[ignore = "opens a real input device"]
fn device_has_syn() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();

    let d = d.set_file(f).unwrap();

    assert!(d.has(&EventType::EV_SYN)); // EV_SYN
    assert!(d.has(&EventCode::EV_SYN(EV_SYN::SYN_REPORT))); // SYN_REPORT
}

#[test]
#[ignore = "opens a real input device"]
fn device_get_value() {
    let d = UninitDevice::new().unwrap();
    let f = File::open("/dev/input/event0").unwrap();

    let d = d.set_file(f).unwrap();

    let v2 = d.event_value(&EventCode::EV_SYN(EV_SYN::SYN_REPORT)); // SYN_REPORT
    assert_eq!(v2, Some(0));
}

#[test]
fn check_event_name() {
    assert_eq!("EV_ABS", EventType::EV_ABS.to_string());
}

#[test]
fn test_timeval() {
    assert_eq!(TimeVal::new(1, 1_000_000), TimeVal::new(2, 0));
    assert_eq!(TimeVal::new(-1, -1_000_000), TimeVal::new(-2, 0));
    assert_eq!(TimeVal::new(1, -1_000_000), TimeVal::new(0, 0));
    assert_eq!(TimeVal::new(-100, 1_000_000 * 100), TimeVal::new(0, 0));
}

#[test]
fn device_set_name_rejects_nul() {
    let mut d = UninitDevice::new().unwrap();
    assert!(d.set_name("a\0b").is_err());
}

#[test]
fn enable_event_code_checks_data_type() {
    let mut d = UninitDevice::new().unwrap();
    let abs = AbsInfo {
        value: 0,
        minimum: 0,
        maximum: 10,
        fuzz: 0,
        flat: 0,
        resolution: 0,
    };
    // EV_ABS without absinfo, EV_KEY with absinfo, EV_REP without value: rejected
    assert!(d
        .enable_event_code(&EventCode::EV_ABS(EV_ABS::ABS_X), CodeData::None)
        .is_err());
    assert!(d
        .enable_event_code(&EventCode::EV_KEY(EV_KEY::KEY_A), CodeData::Abs(abs))
        .is_err());
    assert!(d
        .enable_event_code(&EventCode::EV_REP(EV_REP::REP_DELAY), CodeData::None)
        .is_err());

    d.enable_event_code(&EventCode::EV_ABS(EV_ABS::ABS_X), CodeData::Abs(abs))
        .unwrap();
    d.enable_event_code(&EventCode::EV_KEY(EV_KEY::KEY_A), CodeData::None)
        .unwrap();
    d.enable_event_code(&EventCode::EV_REP(EV_REP::REP_DELAY), CodeData::Rep(250))
        .unwrap();

    assert_eq!(d.abs_info(&EventCode::EV_ABS(EV_ABS::ABS_X)), Some(abs));
    // a valid zero is not an error
    assert_eq!(d.abs_minimum(EV_ABS::ABS_X as u32), Some(0));
    assert_eq!(d.abs_maximum(EV_ABS::ABS_X as u32), Some(10));
    assert_eq!(d.abs_minimum(EV_ABS::ABS_Y as u32), None);
    assert!(d.has(&EventCode::EV_KEY(EV_KEY::KEY_A)));
}

#[test]
fn unknown_event_type_does_not_panic() {
    let code = evdev_rs::util::int_to_event_code(0x1e, 3);
    assert!(matches!(code, EventCode::EV_UNK { .. }));
}
