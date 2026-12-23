//! Stands in for `v8run.rs` in builds without the `v8` feature.
use js::{Res, Vm};

pub fn on() -> bool {
    false
}
pub fn eval(vm: &mut Vm, src: &str, name: &str) -> Res {
    vm.eval(src, name)
}
pub fn eval_module(vm: &mut Vm, src: &str, url: &str) -> Res {
    vm.eval_module(src, url).map(js::Value::obj)
}
pub fn pump(vm: &mut Vm) {
    vm.run_jobs();
}
