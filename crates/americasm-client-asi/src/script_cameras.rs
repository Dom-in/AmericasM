use americasm_script_lua::{NativeArg, NativeResult};

const CREATE: u64 = 0x15B9_93B9_A832_0786;
const CREATE_PARAMS: u64 = 0xD81D_29F4_6746_6460;
const EXISTS: u64 = 0x89B0_28FB_EAC5_2BA8;
const COORD: u64 = 0x611B_6219_0611_82BE;
const POINT: u64 = 0xE3C5_BF3D_6B74_C6CB;
const FOV: u64 = 0x7726_2BD6_D899_91A6;
const ACTIVE: u64 = 0x9EC7_FF37_78D6_A435;
const RENDER: u64 = 0x1B6B_D1B0_CCD7_EE98;
const DESTROY: u64 = 0x2802_AEBA_B198_1F49;

#[derive(Default)]
struct Cameras {
    enabled: bool,
}

impl Cameras {
    fn dispatch(
        &mut self,
        _resource: &str,
        hash: u64,
        args: &[NativeArg],
        mut call: impl FnMut(u64, &[NativeArg]) -> Result<NativeResult, String>,
    ) -> Result<NativeResult, String> {
        call(hash, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use NativeArg::{Float, Int, Vector};

    fn result(value: u64) -> NativeResult {
        NativeResult {
            ret: [value, 0, 0, 0],
            ..NativeResult::default()
        }
    }

    #[test]
    fn script_camera_guard_refuses_unknown_keys_invalid_handles_and_orphan_render() {
        let mut cams = Cameras::default();
        let mut calls = Vec::new();
        let mut native = |hash, _: &[NativeArg]| {
            calls.push(hash);
            Ok(result(7))
        };
        let create = [Int(0x0192_86A9), Int(1)];
        assert_eq!(
            cams.dispatch("shop", CREATE, &create, &mut native)
                .unwrap()
                .ret[0],
            0
        );
        cams.enabled = true;
        for hash in [CREATE, CREATE_PARAMS] {
            let args = [Int(0x1234_5678), Int(1)];
            assert_eq!(
                cams.dispatch("shop", hash, &args, &mut native).unwrap().ret[0],
                0
            );
        }
        for id in [0, -1, 13] {
            for (hash, args) in [
                (COORD, vec![Int(id), Vector([1.0; 3]), Int(0)]),
                (POINT, vec![Int(id), Vector([2.0; 3])]),
                (FOV, vec![Int(id), Float(45.0)]),
                (ACTIVE, vec![Int(id), Int(1)]),
                (DESTROY, vec![Int(id), Int(0)]),
            ] {
                cams.dispatch("shop", hash, &args, &mut native).unwrap();
            }
        }
        let render = [Int(1), Int(0), Int(0), Int(1), Int(0), Int(0)];
        cams.dispatch("shop", RENDER, &render, &mut native).unwrap();
        assert!(
            calls.is_empty(),
            "invalid inputs reached game handlers: {calls:?}"
        );
    }

    #[test]
    fn script_camera_guard_checks_owner_existence_and_six_render_slots() {
        let mut cams = Cameras {
            enabled: true,
            ..Default::default()
        };
        let mut calls = Vec::new();
        let mut run = |who, hash, args: &[NativeArg], exists: bool| {
            cams.dispatch(who, hash, args, |target, _| {
                calls.push(target);
                Ok(result(if target == EXISTS {
                    u64::from(exists)
                } else {
                    42
                }))
            })
            .unwrap()
        };
        assert_eq!(
            run("shop", CREATE, &[Int(0x0192_86A9), Int(0)], true).ret[0],
            42
        );
        run("other", ACTIVE, &[Int(42), Int(1)], true);
        run("shop", ACTIVE, &[Int(42), Int(1)], true);
        let render = [Int(1), Int(0), Int(0), Int(1), Int(0), Int(0)];
        run("shop", RENDER, &render[..5], true);
        run("other", RENDER, &render, true);
        run("shop", RENDER, &render, true);
        run("shop", FOV, &[Int(42), Float(50.0)], false);
        run("shop", ACTIVE, &[Int(42), Int(1)], true);
        run("shop", RENDER, &render, true);
        assert!(calls.contains(&EXISTS));
        calls.retain(|&h| h != EXISTS);
        assert_eq!(calls, [CREATE, ACTIVE, RENDER]);
    }
}
