//! Reprice an itinerary from another query without retaining stop or schedule data.
use super::{cost::CostModel, model::Timetable, time::Time, weighted::Query};

/// Recheck each radius separately. Costs include waiting until the vehicle
/// arrives and the onboard portion of any dwell. The result is only a bound.
pub(super) fn price(
    t: &Timetable,
    q: &Query,
    m: &CostModel,
    rides: &[[u32; 2]],
    horizon: Time,
) -> Option<f64> {
    if rides.is_empty() || rides.len() > q.max_boardings {
        return None;
    }
    let mut previous: Option<(u32, usize)> = None;
    let mut ready = q.departure;
    let mut cost = 0.;
    let mut first = 0;
    for &[start, end] in rides {
        let a = t.connections.get(start as usize)?;
        let b = t.connections.get(end as usize)?;
        if end < start || a.trip != b.trip || !a.pickup || !b.dropoff {
            return None;
        }
        let mode = m.trip_modes[a.trip as usize];
        let walk = match previous {
            None => q.access.iter().find(|e| e.stop == a.from)?.duration,
            Some((stop, from)) => {
                if !m.dynamic {
                    cost += m.transfer(from, mode);
                }
                m.index
                    .transfers(stop as usize)
                    .iter()
                    .find(|e| e.to == a.from)?
                    .duration
            }
        };
        ready = ready.checked_add(walk)?;
        if ready > a.departure {
            return None;
        }
        let boarding = ready.max(a.boarding_arrival);
        if previous.is_none() {
            first = boarding;
        }
        cost += walk as f64 * m.walk
            + (boarding - ready) as f64 * m.wait
            + (b.arrival - boarding) as f64 * m.rates[mode];
        previous = Some((b.to, mode));
        ready = b.arrival;
    }
    let (stop, _) = previous?;
    let walk = q
        .egress
        .iter()
        .filter_map(|e| {
            if stop == e.stop {
                Some(e.duration)
            } else {
                t.walking_from(stop)
                    .iter()
                    .find(|x| x.to == e.stop)?
                    .duration
                    .checked_add(e.duration)
            }
        })
        .min()?;
    if ready.checked_add(walk)? > horizon {
        return None;
    }
    cost += m.total_dynamic_penalty(rides.len() - 1, first, ready) + walk as f64 * m.walk;
    // Summing a whole ride and accumulating its segments can differ by ulps.
    Some(cost + 1e-10 * (1. + cost.abs()))
}
