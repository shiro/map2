macro_rules! string_getter {
    ( $( #[$doc:meta], $func_name:ident, $c_func: ident ),* ) => {
        $(
            #[$doc]
            ///
            /// The returned string borrows from the device; the borrow checker prevents calling
            /// the corresponding setter (which frees the old string) while it is alive.
            fn $func_name (&self) -> Option<&str> {
                unsafe {
                    ptr_to_str(raw::$c_func(self.raw()))
                }
            }
        )*
    };
}

macro_rules! string_setter {
    ( $( $func_name:ident, $c_func: ident ),* ) => {
        $(
            /// Takes `&mut self`: libevdev frees the previous string, so no borrow returned by
            /// the matching getter may be alive. Fails with `InvalidInput` on an interior NUL.
            fn $func_name (&mut self, field: &str) -> std::io::Result<()> {
                let field = CString::new(field).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "string contains a NUL byte")
                })?;
                unsafe {
                    raw::$c_func(self.raw(), field.as_ptr())
                }
                Ok(())
            }
        )*
    };
}

macro_rules! product_getter {
    ( $( $func_name:ident, $c_func: ident ),* ) => {
        $(
            fn $func_name (&self) -> u16 {
                unsafe {
                    raw::$c_func(self.raw()) as u16
                }
            }
        )*
    };
}

macro_rules! product_setter {
    ( $( $func_name:ident, $c_func: ident ),* ) => {
        $(
            fn $func_name (&mut self, field: u16) {
                unsafe {
                    raw::$c_func(self.raw(), field as c_int);
                }
            }
        )*
    };
}

macro_rules! abs_getter {
    ( $( $func_name:ident, $c_func: ident ),* ) => {
        $(
            /// Returns `None` if the device does not have this `EV_ABS` code. A value of `0` is
            /// a valid result.
            fn $func_name (&self, code: u32) -> Option<i32> {
                let has = unsafe {
                    raw::libevdev_has_event_code(self.raw(), EventType::EV_ABS as c_uint, code as c_uint) != 0
                };
                if !has {
                    return None;
                }
                Some(unsafe { raw::$c_func(self.raw(), code as c_uint) as i32 })
            }
        )*
    };
}

macro_rules! abs_setter {
    ( $( $func_name:ident, $c_func: ident ),* ) => {
        $(
            fn $func_name (&mut self,
                               code: u32,
                               val: i32) {
                unsafe {
                    raw::$c_func(self.raw(), code as c_uint, val as c_int);
                }
            }
        )*
    };
}
