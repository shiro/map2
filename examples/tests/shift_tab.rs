use crate::*;
use std::thread;
use std::time::Duration;

io_test2!("tab_tap", "input {tab down}{tab up}", "sleep 100", "output {tab}");
io_test2!("shift_tab_shift_first", "input {shift down}{tab down}{tab up}{shift up}", "sleep 100", "output {shift down}{tab}{shift up}");
io_test2!("shift_tab_tab_first", "input {tab down}{shift down}{tab up}{shift up}", "sleep 100", "output {shift down}{tab}{shift up}");
io_test2!("shift_tab_tab_first_shift_released_last", "input {tab down}{shift down}{shift up}{tab up}", "sleep 100", "output {shift down}{shift up}{tab}");
