pub use guro_sys::*;

/// Environment creation, which takes the expected library version since Gurobi 12.
#[cfg(any(feature = "gurobi13", feature = "gurobi12"))]
pub mod shims {
    use super::*;

    pub unsafe fn empty_env(env: *mut *mut GRBenv) -> c_int {
        let (major, minor, technical) = crate::version();
        unsafe { GRBemptyenvinternal(env, major, minor, technical) }
    }

    pub unsafe fn load_env(env: *mut *mut GRBenv, logfilename: c_str) -> c_int {
        let (major, minor, technical) = crate::version();
        unsafe { GRBloadenvinternal(env, logfilename, major, minor, technical) }
    }
}

#[cfg(not(any(feature = "gurobi13", feature = "gurobi12")))]
pub mod shims {
    use super::*;

    pub unsafe fn empty_env(env: *mut *mut GRBenv) -> c_int {
        unsafe { GRBemptyenv(env) }
    }

    pub unsafe fn load_env(env: *mut *mut GRBenv, logfilename: c_str) -> c_int {
        unsafe { GRBloadenv(env, logfilename) }
    }
}
