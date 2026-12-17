//! Two directions through the same eight-lane shuffle. Ignored bytes in
//! an expansion have their high bit set. Only the leading significant
//! bytes of a packed shuffle are used.
struct Routes {
    expand: [u64; 256],
    pack: [u64; 256],
}

static ROUTES: Routes = {
    let mut t = Routes {
        expand: [0; 256],
        pack: [0; 256],
    };
    let mut mask = 0;
    while mask < 256 {
        let mut next = 0;
        let mut lane = 0;
        while lane < 8 {
            if mask & (1 << lane) == 0 {
                t.expand[mask] |= (next as u64) << (lane * 8);
                t.pack[mask] |= (lane as u64) << (next * 8);
                next += 1;
            } else {
                t.expand[mask] |= 128 << (lane * 8);
            }
            lane += 1;
        }
        mask += 1;
    }
    t
};

// Add a uniform offset to the second half. Each index stays in its byte.
const ONES: u64 = 0x0101_0101_0101_0101;

#[inline(always)]
pub(super) fn expand(mask: u16) -> (u64, u64) {
    let [a, b] = mask.to_le_bytes();
    let used = u64::from(a.count_zeros());
    (
        ROUTES.expand[a as usize],
        ROUTES.expand[b as usize] + used * ONES,
    )
}

#[inline(always)]
pub(super) fn packed(mask: u16) -> (u64, u64) {
    let [a, b] = mask.to_le_bytes();
    (ROUTES.pack[a as usize], ROUTES.pack[b as usize] + 8 * ONES)
}
