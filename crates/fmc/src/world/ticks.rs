use std::{cmp::Ordering, collections::BinaryHeap, time::Duration};

use crate::{
    bevy::platform::collections::HashMap,
    blocks::{BlockId, BlockPosition},
    prelude::*,
    random::Rng,
    world::WorldMap,
};

pub(super) struct TicksPlugin;
impl Plugin for TicksPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TickSchedule>()
            .add_message::<ScheduledTick>()
            .add_systems(PreUpdate, send_scheduled_ticks);
    }
}

#[derive(Message, PartialEq, Eq)]
pub struct ScheduledTick {
    pub position: BlockPosition,
    pub block_id: BlockId,
    due: Duration,
}

impl Ord for ScheduledTick {
    fn cmp(&self, other: &Self) -> Ordering {
        other.due.cmp(&self.due)
    }
}

impl PartialOrd for ScheduledTick {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy)]
enum TickMode {
    OnLoad,
    OnRepeat { min_seconds: f32, max_seconds: f32 },
}

#[derive(Resource)]
pub struct TickSchedule {
    pub max_ticks_per_update: usize,
    modes: Vec<Option<TickMode>>,
    queue: BinaryHeap<ScheduledTick>,
    due_times: HashMap<BlockPosition, Duration>,
    now: Duration,
    rng: Rng,
}

impl Default for TickSchedule {
    fn default() -> Self {
        Self {
            max_ticks_per_update: 1024,
            modes: Vec::default(),
            queue: BinaryHeap::default(),
            due_times: HashMap::default(),
            now: Duration::ZERO,
            rng: Rng::default(),
        }
    }
}

impl TickSchedule {
    pub fn tick_on_load(&mut self, block_id: BlockId) {
        self.set_mode(block_id, TickMode::OnLoad);
    }

    #[track_caller]
    pub fn tick_on_repeat(&mut self, block_id: BlockId, min_seconds: f32, max_seconds: f32) {
        assert!(
            min_seconds > 0.0 && min_seconds <= max_seconds,
            "Invalid tick interval: {} to {} seconds",
            min_seconds,
            max_seconds
        );

        self.set_mode(
            block_id,
            TickMode::OnRepeat {
                min_seconds,
                max_seconds,
            },
        );
    }

    pub fn schedule(&mut self, position: BlockPosition, block_id: BlockId, delay: Duration) {
        let due = self.now + delay;

        self.due_times.insert(position, due);
        self.queue.push(ScheduledTick {
            position,
            block_id,
            due,
        });
    }

    pub fn is_scheduled(&self, position: BlockPosition) -> bool {
        self.due_times.contains_key(&position)
    }

    pub(super) fn is_registered(&self, block_id: BlockId) -> bool {
        self.get_mode(block_id).is_some()
    }

    pub(super) fn block_loaded(&mut self, position: BlockPosition, block_id: BlockId) {
        if self.is_scheduled(position) {
            return;
        }

        match self.get_mode(block_id) {
            Some(TickMode::OnLoad) => self.schedule(position, block_id, Duration::ZERO),
            Some(TickMode::OnRepeat { .. }) => self.schedule_repeat(position, block_id),
            None => (),
        }
    }

    pub(super) fn block_changed(&mut self, position: BlockPosition, from: BlockId, to: BlockId) {
        if from == to {
            return;
        }

        self.due_times.remove(&position);
        self.schedule_repeat(position, to);
    }

    fn get_mode(&self, block_id: BlockId) -> Option<TickMode> {
        self.modes.get(block_id as usize).copied().flatten()
    }

    fn set_mode(&mut self, block_id: BlockId, mode: TickMode) {
        let index = block_id as usize;
        if index >= self.modes.len() {
            self.modes.resize(index + 1, None);
        }
        self.modes[index] = Some(mode);
    }

    fn schedule_repeat(&mut self, position: BlockPosition, block_id: BlockId) {
        let Some(TickMode::OnRepeat {
            min_seconds,
            max_seconds,
        }) = self.get_mode(block_id)
        else {
            return;
        };

        let delay = min_seconds + self.rng.next_f32() * (max_seconds - min_seconds);
        self.schedule(position, block_id, Duration::from_secs_f32(delay));
    }

    fn pop_queue(&mut self) -> Option<ScheduledTick> {
        while self.queue.peek().is_some_and(|tick| tick.due <= self.now) {
            let tick = self.queue.pop()?;

            if self.due_times.get(&tick.position) == Some(&tick.due) {
                self.due_times.remove(&tick.position);
                return Some(tick);
            }
        }

        None
    }
}

fn send_scheduled_ticks(
    time: Res<Time>,
    world_map: Res<WorldMap>,
    mut tick_schedule: ResMut<TickSchedule>,
    mut tick_writer: MessageWriter<ScheduledTick>,
) {
    tick_schedule.now = time.elapsed();

    for _ in 0..tick_schedule.max_ticks_per_update {
        let Some(tick) = tick_schedule.pop_queue() else {
            break;
        };

        if world_map.get_block(tick.position) != Some(tick.block_id) {
            continue;
        }

        tick_schedule.schedule_repeat(tick.position, tick.block_id);
        tick_writer.write(tick);
    }
}
