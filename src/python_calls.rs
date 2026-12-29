//! Keeps the end of a script from crashing while other threads are still busy in map2.
//!
//! When the interpreter shuts down, it ends every other thread that wants the GIL: a daemon thread that waits in
//! `mapper.sync()`, or a map2 thread whose callback is still running. Python 3.10 to 3.12 do so with
//! `pthread_exit()`, which unwinds the stack. With Rust frames on it, that ends in an abort ("FATAL: exception not
//! rethrown"), or destructors run that use Python objects without the GIL. Newer versions let such a thread hang instead, and so does pyo3 in `Python::with_gil()`, but not for other calls.
//!
//! So the functions below stop the unwinding right where it would enter Rust code, and let the thread hang there: the
//! destructor of [`Hang`] never returns. No Rust frame is unwound and nothing is dropped. The process ends as usual,
//! as it doesn't wait for these threads. No lock is held meanwhile, by the rule in [`crate::user_code`].
//!
//! build.rs makes the linker send all calls of these functions here, those in pyo3 included. The list has every
//! function called by map2 or pyo3 that can take the GIL again, because it does so itself or because it can run Python
//! code: an attribute can be a property, dropping an object can run `__del__`, an allocation can start the garbage
//! collector.
//! `PyObject_CallMethodObjArgs` is missing, because a function with variable arguments can't be wrapped: use
//! `call_method1(name, ())` instead of `call_method0(name)`. tests/python/test_exit_with_busy_threads.py checks that the
//! extension module uses no other functions than these and those it knows to be harmless.

use std::ffi::{c_char, c_int, c_long};

use pyo3::ffi::{
    Py_ssize_t, PyGILState_STATE, PyMethodDef, PyModuleDef, PyObject, PyThreadState, PyType_Spec, PyTypeObject,
};

/// Lets the thread hang when it's dropped.
struct Hang;

impl Drop for Hang {
    fn drop(&mut self) {
        loop {
            std::thread::park();
        }
    }
}

/// Defines `__wrap_<name>`, which calls the function itself as `__real_<name>` (see `ld --wrap`).
macro_rules! guarded {
    ($(fn $name:ident($($arg:ident: $ty:ty),*) $(-> $ret:ty)?;)*) => {$(
        const _: () = {
            unsafe extern "C-unwind" {
                #[link_name = concat!("__real_", stringify!($name))]
                fn real($($arg: $ty),*) $(-> $ret)?;
            }

            #[unsafe(export_name = concat!("__wrap_", stringify!($name)))]
            unsafe extern "C" fn wrap($($arg: $ty),*) $(-> $ret)? {
                let hang = Hang;
                let ret = unsafe { real($($arg),*) };
                std::mem::forget(hang);
                ret
            }
        };
    )*};
}

type Obj = *mut PyObject;

// build.rs reads this list: one function per line
guarded! {
    fn PyEval_RestoreThread(state: *mut PyThreadState);
    fn PyGILState_Release(state: PyGILState_STATE);

    fn PyObject_Call(f: Obj, args: Obj, kwargs: Obj) -> Obj;
    fn PyObject_CallNoArgs(f: Obj) -> Obj;
    fn PyEval_EvalCode(code: Obj, globals: Obj, locals: Obj) -> Obj;
    fn PyImport_Import(name: Obj) -> Obj;
    fn Py_CompileString(code: *const c_char, path: *const c_char, start: c_int) -> Obj;
    fn PyImport_AddModule(name: *const c_char) -> Obj;
    fn PyImport_ExecCodeModuleEx(name: *const c_char, code: Obj, path: *const c_char) -> Obj;

    fn PyObject_GetAttr(obj: Obj, name: Obj) -> Obj;
    fn PyObject_SetAttr(obj: Obj, name: Obj, value: Obj) -> c_int;
    fn PyObject_SetAttrString(obj: Obj, name: *const c_char, value: Obj) -> c_int;
    fn PyObject_GetItem(obj: Obj, key: Obj) -> Obj;
    fn PyObject_SetItem(obj: Obj, key: Obj, value: Obj) -> c_int;
    fn PyObject_DelItem(obj: Obj, key: Obj) -> c_int;
    fn PyObject_GetIter(obj: Obj) -> Obj;
    fn PyIter_Next(iter: Obj) -> Obj;
    fn PyObject_Size(obj: Obj) -> Py_ssize_t;
    fn PyObject_IsTrue(obj: Obj) -> c_int;
    fn PyObject_IsInstance(obj: Obj, class: Obj) -> c_int;
    fn PyObject_RichCompare(a: Obj, b: Obj, op: c_int) -> Obj;
    fn PyObject_Repr(obj: Obj) -> Obj;
    fn PyObject_Str(obj: Obj) -> Obj;
    fn PyFloat_AsDouble(obj: Obj) -> f64;
    fn PyLong_AsLong(obj: Obj) -> c_long;
    fn PyNumber_Index(obj: Obj) -> Obj;
    fn PyNumber_Rshift(a: Obj, b: Obj) -> Obj;
    fn PySequence_Size(obj: Obj) -> Py_ssize_t;
    fn PySequence_GetItem(obj: Obj, index: Py_ssize_t) -> Obj;
    fn PySequence_Contains(obj: Obj, value: Obj) -> c_int;
    fn PyMapping_Size(obj: Obj) -> Py_ssize_t;
    fn PyMapping_Keys(obj: Obj) -> Obj;
    fn PyMapping_Values(obj: Obj) -> Obj;
    fn PyDict_GetItemWithError(dict: Obj, key: Obj) -> Obj;
    fn PyDict_SetItem(dict: Obj, key: Obj, value: Obj) -> c_int;
    fn PySet_Add(set: Obj, value: Obj) -> c_int;

    fn PyErr_CheckSignals() -> c_int;
    fn PyErr_SetObject(kind: Obj, value: Obj);
    fn PyErr_SetString(kind: Obj, message: *const c_char);
    fn PyErr_Restore(kind: Obj, value: Obj, traceback: Obj);
    fn PyErr_NormalizeException(kind: *mut Obj, value: *mut Obj, traceback: *mut Obj);
    fn PyException_SetCause(err: Obj, cause: Obj);
    fn PyException_SetTraceback(err: Obj, traceback: Obj) -> c_int;
    fn PyErr_PrintEx(set_vars: c_int);
    fn PyErr_Print();
    fn PyErr_WriteUnraisable(obj: Obj);
    fn PyErr_WarnEx(category: Obj, message: *const c_char, level: Py_ssize_t) -> c_int;
    fn PyTraceBack_Print(traceback: Obj, file: Obj) -> c_int;

    fn _Py_DecRef(obj: Obj);
    fn PyObject_ClearWeakRefs(obj: Obj);
    fn PyTuple_New(len: Py_ssize_t) -> Obj;
    fn PyList_New(len: Py_ssize_t) -> Obj;
    fn PyDict_New() -> Obj;
    fn PyDict_Keys(dict: Obj) -> Obj;
    fn PyFrozenSet_New(values: Obj) -> Obj;
    fn PyWeakref_NewRef(obj: Obj, callback: Obj) -> Obj;
    fn PyCMethod_New(def: *mut PyMethodDef, this: Obj, module: Obj, class: *mut PyTypeObject) -> Obj;
    fn PyModule_Create2(def: *mut PyModuleDef, version: c_int) -> Obj;
    fn PyModule_NewObject(name: Obj) -> Obj;
    fn PyErr_NewExceptionWithDoc(name: *const c_char, doc: *const c_char, base: Obj, dict: Obj) -> Obj;
    fn PyType_FromSpec(spec: *mut PyType_Spec) -> Obj;
    fn PyType_GenericAlloc(class: *mut PyTypeObject, items: Py_ssize_t) -> Obj;
}
