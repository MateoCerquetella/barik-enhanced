//! CoreLocation lookup, kept entirely on the main thread.
//!
//! `CLLocationManager` and its delegate live in a main-thread registry keyed
//! by widget id, so the widget itself stays free of non-`Send` handles and
//! dropping it tears them down on the main thread.

// CLGeocoder/CLPlacemark are deprecated in favor of MapKit; the Swift app uses them too.
#![allow(deprecated)]

use super::{Coords, State};
use crate::poll::Poller;
use crate::widgets::Shared;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_core_location::{
    kCLLocationAccuracyThreeKilometers, CLGeocoder, CLLocation, CLLocationManager, CLLocationManagerDelegate,
    CLPlacemark,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Weak;

/// Swift only refetched when the position moved more than this (meters).
const MIN_MOVE: f64 = 1000.0;

pub struct Sink {
    pub state: Shared<State>,
    pub coords: Coords,
    pub poller: Weak<Poller>,
}

pub struct Ivars {
    sink: Sink,
    last: RefCell<Option<Retained<CLLocation>>>,
    geocoder: Retained<CLGeocoder>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and the class has no Drop impl.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "BarikWeatherLocationDelegate"]
    #[ivars = Ivars]
    struct LocationDelegate;

    unsafe impl NSObjectProtocol for LocationDelegate {}

    unsafe impl CLLocationManagerDelegate for LocationDelegate {
        #[unsafe(method(locationManager:didUpdateLocations:))]
        fn did_update_locations(&self, manager: &CLLocationManager, locations: &NSArray<CLLocation>) {
            let Some(location) = locations.lastObject() else { return };
            unsafe { manager.stopUpdatingLocation() };
            let iv = self.ivars();
            if let Some(last) = iv.last.borrow().as_ref() {
                if unsafe { location.distanceFromLocation(last) } < MIN_MOVE {
                    return;
                }
            }
            let c = unsafe { location.coordinate() };
            *iv.sink.coords.lock().unwrap_or_else(|e| e.into_inner()) = Some((c.latitude, c.longitude));
            if let Some(p) = iv.sink.poller.upgrade() {
                p.poke();
            }
            let state = iv.sink.state.clone();
            let done: RcBlock<dyn Fn(*mut NSArray<CLPlacemark>, *mut NSError)> =
                RcBlock::new(move |placemarks: *mut NSArray<CLPlacemark>, _err: *mut NSError| {
                    // SAFETY: CoreLocation passes a valid array or nil.
                    let name = unsafe { placemarks.as_ref() }
                        .and_then(|a| a.firstObject())
                        .and_then(|p| unsafe { p.locality() })
                        .map(|s| s.to_string());
                    state.update(|st| st.place = Some(name.unwrap_or_else(|| "Unknown".into())));
                });
            unsafe { iv.geocoder.reverseGeocodeLocation_completionHandler(&location, RcBlock::as_ptr(&done)) };
            *iv.last.borrow_mut() = Some(location);
        }

        #[unsafe(method(locationManager:didFailWithError:))]
        fn did_fail_with_error(&self, _manager: &CLLocationManager, _error: &NSError) {
            self.ivars().sink.state.update(|st| st.error = Some("Location unavailable".into()));
        }
    }
);

impl LocationDelegate {
    fn new(mtm: MainThreadMarker, sink: Sink) -> Retained<Self> {
        let ivars = Ivars { sink, last: RefCell::new(None), geocoder: unsafe { CLGeocoder::new() } };
        let this = Self::alloc(mtm).set_ivars(ivars);
        // SAFETY: NSObject's `init` signature is correct.
        unsafe { msg_send![super(this), init] }
    }
}

struct Active {
    manager: Retained<CLLocationManager>,
    _delegate: Retained<LocationDelegate>,
}

thread_local! {
    static ACTIVE: RefCell<HashMap<u64, Active>> = RefCell::new(HashMap::new());
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Requests one location fix (Swift `requestLocation`) and reports it to `sink`.
pub fn start(sink: Sink) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    crate::sys::run_on_main(move || {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let delegate = LocationDelegate::new(mtm, sink);
        let manager = unsafe { CLLocationManager::new() };
        unsafe {
            manager.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
            manager.setDesiredAccuracy(kCLLocationAccuracyThreeKilometers);
            manager.requestWhenInUseAuthorization();
            manager.requestLocation();
        }
        ACTIVE.with(|a| a.borrow_mut().insert(id, Active { manager, _delegate: delegate }));
    });
    id
}

pub fn stop(id: u64) {
    crate::sys::run_on_main(move || {
        if let Some(active) = ACTIVE.with(|a| a.borrow_mut().remove(&id)) {
            unsafe {
                active.manager.stopUpdatingLocation();
                active.manager.setDelegate(None);
            }
        }
    });
}
