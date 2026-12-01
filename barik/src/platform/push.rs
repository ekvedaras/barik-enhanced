//! The distributed notifications behind [`crate::cli`].

use crate::cli::Command;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSDistributedNotificationCenter, NSNotification, NSString};

pub fn post(command: &Command) {
    let (name, object) = command.notification();
    let object = object.map(NSString::from_str);
    unsafe {
        NSDistributedNotificationCenter::defaultCenter().postNotificationName_object_userInfo_deliverImmediately(
            &NSString::from_str(name),
            object.as_deref(),
            None,
            true,
        );
    }
}

pub fn object_string(notification: &NSNotification) -> Option<String> {
    let object: Retained<AnyObject> = notification.object()?;
    object.downcast::<NSString>().ok().map(|s| s.to_string())
}
