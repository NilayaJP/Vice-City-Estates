//! The brain: takes the player's wishes (buy, sell, sleep, upgrade) and the passing of game time,
//! applies the rules, and asks the game side to do the rest through the [`Host`] trait.
//!
//! The mod's own state is written to its file after every change. The game's save is requested
//! after every change of money too, so a crash cannot leave the two far apart.

use std::path::PathBuf;

use super::calendar::{civil_from_days, days_from_civil, Clock, GameDate};
use super::catalog::{self, Catalog, Property};
use super::events::{self, Context, Event};
use super::offers::{self, Offer};
use super::options::{Options, MAX_BROKER_FEE_PERCENT};
use super::parking::{self, Tracked};
use super::persist::{self, Loaded};
use super::rest::{self, RestRefusal, RestTarget};
use super::skip;
use super::state::{
    BillKind, Payment, Purchase, Refusal, Rental, Sale, Settled, State, ValueScale, Viewing, Work,
    WorkKind, MAX_CATCH_UP,
};
use super::storage::{self, StorageRefusal};
use super::text::Msg;
use super::travel::{self, TravelRefusal};
use super::upgrades::{Kind as UpgradeKind, UpgradeRefusal};

/// What the game side offers.
pub trait Host {
    /// Money the mod may use (cash and bank together).
    fn available_money(&mut self) -> i64;
    /// Takes money from the player; `false` if the game did not do it.
    fn charge(&mut self, amount: i64) -> bool;
    /// Gives money to the player.
    fn credit(&mut self, amount: i64) -> bool;
    fn today(&mut self) -> Option<GameDate>;
    fn clock(&mut self) -> Option<Clock>;
    /// Moves the game clock forward.
    fn add_time(&mut self, hours: u32, minutes: u32) -> bool;
    /// Asks the game to save; `false` if it refused or is busy.
    fn autosave(&mut self) -> bool;
    /// Seconds of real time since the game started (for cooldowns).
    fn real_seconds(&mut self) -> u64;
    /// Not wanted and not in a mission.
    fn is_calm(&mut self) -> bool;
    /// 0 to 100: how far the player is in the game.
    fn progress_percent(&mut self) -> u32;
    fn player_position(&mut self) -> Option<[f32; 3]>;
    /// What happened around the player's homes this month.
    fn event_context(&mut self, month_of_year: u32) -> Context;
    fn notify(&mut self, text: &str);
    /// Puts the player inside the named interior (the host keeps the world loaded and waits
    /// for ground and collision); `false` if that is not possible now.
    fn enter_interior(&mut self, interior: &str) -> bool;
    /// Puts the player outside at `door`; `false` if that is not possible now.
    fn leave_interior(&mut self, door: [f32; 3]) -> bool;
    fn player_in_interior(&mut self, interior: &str) -> bool;
    /// The player's tracked vehicles (a snapshot that can be a minute old).
    fn tracked_vehicles(&mut self) -> Vec<Tracked>;
    /// Moves a parked vehicle to `to`; `false` if the game did not do it (the car stays).
    fn move_vehicle(&mut self, key: u32, to: [f32; 3]) -> bool;
    /// Moves the game clock forward by whole hours (resting); `false` if the game refused.
    fn skip_time(&mut self, hours_forward: u32) -> bool;
    /// No wanted level and no fight going on (resting needs it).
    fn calm(&self) -> bool;
    /// Gives the recovery effect of a rest, level 1 to 3; `false` if that is not possible.
    fn apply_rest(&mut self, level: u8) -> bool;
    /// How many of the item (an opaque id the game side maps) the player carries.
    fn item_count(&self, id: &str) -> u32;
    /// Takes `count` of the item from the player; `false` if the game did not do it.
    fn take_item(&mut self, id: &str, count: u32) -> bool;
    /// Gives `count` of the item to the player; `false` if the game did not (a full inventory).
    fn give_item(&mut self, id: &str, count: u32) -> bool;
    /// What the player carries that could be stored, as (item id, count). Empty while the game
    /// side cannot list the inventory.
    fn carried_items(&self) -> Vec<(String, u32)> {
        Vec::new()
    }
    /// Moves the player (and the vehicle they sit in, if the game can) to `pos`; `false` if the
    /// game did not do it.
    fn travel_to(&mut self, pos: [f32; 3]) -> bool;
    /// The player sits in a vehicle.
    fn in_vehicle(&self) -> bool {
        false
    }
    /// The player is inside any interior (also one the catalog does not know).
    fn in_any_interior(&self) -> bool {
        false
    }
    /// Switches a furnishing set (an opaque name from the catalog's `furnish` lines) of the
    /// property's interior on or off; `false` if the game did not do it.
    fn set_furnishing(&mut self, property: &str, set: &str, active: bool) -> bool;
    /// How the last move of the player that the host accepted (`enter_interior`,
    /// `leave_interior`, `travel_to` returned true) is going. A host that moves the player at
    /// once never says `Busy` (the default: `Idle`). A host that moves over several frames says
    /// `Busy` until it is over, then `Done` or `Failed` until the next move starts.
    fn move_state(&mut self) -> MoveState {
        MoveState::Idle
    }
}

/// See [`Host::move_state`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveState {
    /// No move is known (or the host moves at once).
    Idle,
    /// The game is still moving the player.
    Busy,
    /// The last move ended where it should.
    Done,
    /// The last move did not happen or did not end where it should.
    Failed,
}

/// A move of the player the host is still carrying out, and what to do when it ends.
#[derive(Clone, Debug, PartialEq)]
enum PendingMove {
    /// Into the interior of a viewing.
    View { id: String },
    /// Out of a viewing, back to its door.
    LeaveView,
    /// Out of an interrupted viewing after a load.
    Restore,
    /// Fast travel; the fare is refunded if it fails. `held`: the part of the fare written to
    /// the file as owed back while the trip runs.
    Travel {
        id: String,
        fare: i64,
        now: Option<i64>,
        held: i64,
    },
    /// Out of a home that was sold or lost.
    Outside,
}

/// How close the player must be to a property's entrance to use it.
pub const ENTRANCE_RADIUS: f32 = 25.0;

pub struct Controller {
    pub catalog: Catalog,
    pub options: Options,
    pub state: State,
    path: Option<PathBuf>,
    last_skip: Option<u64>,
    /// Set when the state file belongs to a newer mod: nothing is saved over it.
    frozen: bool,
    rivals: Vec<String>,
    notices: Vec<Msg>,
    /// Forced sales whose payout the game refused; told once, retried every tick.
    payout_pending: Vec<String>,
    /// The player was told that leaving an interrupted viewing failed.
    restore_warned: bool,
    /// Lost homes whose goods custody could not take; told once each.
    custody_full_warned: Vec<String>,
    /// The home the player was at on the last tick (its furnishing is set up on arrival).
    furnish_here: Option<String>,
    /// Homes whose furnishing the game could not set up; told once each.
    furnish_warned: Vec<String>,
    /// A move of the player the game is still carrying out.
    moving: Option<PendingMove>,
}

impl Controller {
    /// Starts from the files next to the DLL: the catalog and options are given, the state is
    /// loaded from `path` (None keeps everything in memory, for tests).
    ///
    /// The caller must call [`Controller::restore_after_load`] once the game can move the
    /// player, so a viewing that was interrupted (a crash, a reload) ends at the door.
    pub fn start(
        catalog: Catalog,
        options: Options,
        path: Option<PathBuf>,
        seed: u64,
        rivals: Vec<String>,
    ) -> Controller {
        let mut notices = Vec::new();
        let mut frozen = false;
        let state = match path.as_deref().map(persist::load) {
            Some(Loaded::Ok(s)) => s,
            Some(Loaded::FromBackup(s, _)) => {
                notices.push(Msg::StateFileRestored);
                s
            }
            Some(Loaded::Reset { .. }) => {
                notices.push(Msg::StateFileDamaged);
                State::new(seed, &catalog)
            }
            Some(Loaded::TooNew(v)) => {
                notices.push(Msg::StateFileTooNew(v));
                frozen = true;
                State::new(seed, &catalog)
            }
            Some(Loaded::Fresh) | None => State::new(seed, &catalog),
        };
        let mut state = state;
        if state.game_save_pending {
            // told once; the next save of the mod's state forgets the marker
            notices.push(Msg::StorageNotInGameSave);
            state.game_save_pending = false;
        }
        Controller {
            catalog,
            options,
            state,
            path,
            last_skip: None,
            frozen,
            rivals,
            notices,
            payout_pending: Vec::new(),
            restore_warned: false,
            custody_full_warned: Vec::new(),
            furnish_here: None,
            furnish_warned: Vec::new(),
            moving: None,
        }
    }

    /// True while the game is still moving the player for the mod (into or out of an interior,
    /// or on a trip); other moves are refused meanwhile. `tick` sees the end of it.
    pub fn moving(&self) -> bool {
        self.moving.is_some()
    }

    /// Checks on a move in progress and finishes it when the game is done with it.
    fn poll_move(&mut self, host: &mut dyn Host) {
        let Some(pending) = self.moving.clone() else {
            return;
        };
        let ok = match host.move_state() {
            MoveState::Busy => return,
            MoveState::Done => true,
            // a host that forgot the move: treated as failed, never as done
            MoveState::Failed | MoveState::Idle => false,
        };
        self.moving = None;
        match pending {
            PendingMove::View { id } => {
                if ok {
                    self.viewing_started(host, &id);
                } else {
                    self.viewing_failed(host, &id);
                }
            }
            PendingMove::LeaveView => {
                if ok {
                    self.viewing_left(host);
                } else {
                    self.refuse(host, Refusal::DoorFailed);
                }
            }
            PendingMove::Restore => {
                if ok {
                    self.restore_warned = false;
                    self.state.viewing = None;
                    self.save_state();
                } else if !self.restore_warned {
                    self.restore_warned = true;
                    self.refuse(host, Refusal::DoorFailed);
                }
            }
            PendingMove::Travel {
                id,
                fare,
                now,
                held,
            } => {
                if ok {
                    self.travel_done(host, &id, fare, now, held);
                } else {
                    self.travel_failed(host, fare, held);
                }
            }
            PendingMove::Outside => {
                if !ok {
                    self.refuse(host, Refusal::DoorFailed);
                }
            }
        }
    }

    /// True while the mod must not act (its file is from a newer version).
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    fn say(&mut self, host: &mut dyn Host, msg: Msg) {
        host.notify(&super::text::render(self.options.language, &msg));
    }

    /// Shows what start-up found (call once, when the game can show text).
    pub fn flush_startup_notices(&mut self, host: &mut dyn Host) {
        for m in std::mem::take(&mut self.notices) {
            self.say(host, m);
        }
    }

    fn save_state(&mut self) {
        if self.frozen {
            return;
        }
        if let Some(path) = &self.path {
            let _ = persist::save(path, &self.state);
        }
    }

    fn after_money_change(&mut self, host: &mut dyn Host) {
        self.save_state();
        if host.autosave() && self.state.game_save_pending {
            // the confirmed save holds the earlier storage change too
            self.state.game_save_pending = false;
            self.save_state();
        }
    }

    /// After a stash, safe or custody change: the marker is saved first, so a game save that is
    /// refused (or a crash before it) is reported after the next load.
    fn after_storage_change(&mut self, host: &mut dyn Host) {
        self.state.game_save_pending = true;
        self.after_money_change(host);
    }

    pub fn property(&self, id: &str) -> Option<&Property> {
        self.catalog.get(id)
    }

    /// The property whose entrance the player stands at, if any (any in the catalog).
    pub fn property_here(&self, host: &mut dyn Host) -> Option<String> {
        let at = host.player_position()?;
        self.catalog
            .properties
            .iter()
            .find(|p| distance(p.entrance, at) <= ENTRANCE_RADIUS)
            .map(|p| p.id.clone())
    }

    fn name(&self, id: &str) -> String {
        self.catalog
            .get(id)
            .map_or_else(|| id.to_string(), |p| p.name.clone())
    }

    fn refuse(&mut self, host: &mut dyn Host, r: Refusal) {
        self.say(host, Msg::Refused(r));
    }

    pub fn buy(&mut self, host: &mut dyn Host, id: &str, payment: Payment) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let available = host.available_money();
        let progress = host.progress_percent();
        let plan: Purchase = match self.state.prepare_buy(
            &self.catalog,
            &self.options,
            id,
            progress,
            payment,
            available,
        ) {
            Ok(p) => p,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if plan.charge > 0 && !host.charge(plan.charge) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NotEnoughMoney {
                needed: plan.charge,
                available,
            });
        }
        let month = host.today().map_or(0, |d| d.month_index());
        let (name, price, financed) = (self.name(id), plan.price, plan.loan.is_some());
        self.state.commit_buy(plan, month);
        self.end_viewing_of(id);
        self.say(
            host,
            Msg::Bought {
                name,
                price,
                financed,
            },
        );
        self.after_money_change(host);
        Ok(())
    }

    /// Sells an owned home the player stands at (inside, at its entrance or door spot), while
    /// calm and not viewing, at its market value. See [`Controller::sale_quote`] for the numbers.
    pub fn sell(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        self.sell_at(host, id, None)
    }

    /// Accepts the buyer's offer that is open today, on the same terms as a sale (not with offers
    /// switched off in the options).
    pub fn accept_offer(&mut self, host: &mut dyn Host) -> Result<(), Refusal> {
        let today = host.today().map(days_from_civil);
        let offer = self
            .state
            .offer
            .clone()
            .filter(|o| self.options.offers_enabled && today.is_some_and(|t| o.open_on(t)));
        match offer {
            Some(o) => self.sell_at(host, &o.id, Some(o.price)),
            None => {
                self.refuse(host, Refusal::NoOffer);
                Err(Refusal::NoOffer)
            }
        }
    }

    /// What selling `id` brings: its value (or `price`, an offer's), the loan paid off, the
    /// agent's cut at the options' rate and what is left for the player (never negative).
    pub fn sale_quote(
        &self,
        host: &mut dyn Host,
        id: &str,
        price: Option<i64>,
    ) -> Result<Sale, Refusal> {
        let fee = i64::from(self.options.broker_fee_percent.min(MAX_BROKER_FEE_PERCENT));
        let scale = self.value_scale(host);
        self.state
            .prepare_sale(&self.catalog, id, scale, fee, price)
    }

    /// The price level and progress that scale sale values like purchase prices.
    pub fn value_scale(&self, host: &mut dyn Host) -> ValueScale {
        ValueScale::new(&self.options, host.progress_percent())
    }

    /// The buyer's offer for `id` that is open today, if any (none with offers switched off).
    pub fn open_offer(&self, host: &mut dyn Host, id: &str) -> Option<Offer> {
        if !self.options.offers_enabled {
            return None;
        }
        let today = host.today().map(days_from_civil)?;
        self.state
            .offer
            .clone()
            .filter(|o| o.id == id && o.open_on(today) && self.state.owned(id).is_some())
    }

    fn check_sale(&self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.state.viewing.is_some() {
            return Err(Refusal::WhileViewing);
        }
        if !host.calm() {
            return Err(Refusal::NotCalm);
        }
        if self.state.owned(id).is_none() {
            return Err(Refusal::NotOwned);
        }
        if self.state.in_forced_sale(id) {
            return Err(Refusal::InArrears);
        }
        if !self.at_home(host, id) {
            return Err(Refusal::NotAtEntrance);
        }
        Ok(())
    }

    /// The sale: checked, the game credits the net, only then the home is gone. A player inside
    /// is put in front of the door (if that fails the sale still stands and the player is told),
    /// cars in its zones are moved out and the stash goes to custody, as in an eviction.
    fn sell_at(
        &mut self,
        host: &mut dyn Host,
        id: &str,
        price: Option<i64>,
    ) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let checked = self
            .check_sale(host, id)
            .and_then(|()| self.sale_quote(host, id, price));
        let sale: Sale = match checked {
            Ok(s) => s,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if sale.net > 0 && !host.credit(sale.net) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NothingToDo);
        }
        let name = self.name(id);
        self.state.commit_sell(&sale);
        // the credit is done: the file says sold before the game is asked to move anyone
        self.save_state();
        let outside = self.put_outside(host, id);
        self.say(
            host,
            Msg::Sold {
                name: name.clone(),
                net: sale.net,
            },
        );
        if !outside {
            self.say(host, Msg::SoldStillInside { name });
        }
        self.sweep_to_custody(host);
        self.after_money_change(host);
        Ok(())
    }
    /// Buying or renting from inside ends the viewing; the player stays where they are.
    fn end_viewing_of(&mut self, id: &str) {
        if self.state.viewing.as_ref().is_some_and(|v| v.id == id) {
            self.state.viewing = None;
        }
    }

    /// Free, no time limit: the player at the entrance is put inside; the spot in front of the
    /// door is remembered for leaving. Changes no money and no ownership.
    pub fn view(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let checked = (|| {
            if self.moving.is_some() {
                return Err(Refusal::Moving);
            }
            if self.state.viewing.is_some() {
                return Err(Refusal::NothingToDo);
            }
            let p = self.catalog.get(id).ok_or(Refusal::UnknownProperty)?;
            p.availability().map_err(Refusal::from)?;
            let interior = p.interior.clone().ok_or(Refusal::NoInterior)?;
            let door = host
                .player_position()
                .filter(|d| d.iter().all(|v| v.is_finite()))
                .ok_or(Refusal::NotAtEntrance)?;
            if distance(p.entrance, door) > ENTRANCE_RADIUS {
                return Err(Refusal::NotAtEntrance);
            }
            Ok((interior, door))
        })();
        let (interior, door) = match checked {
            Ok(x) => x,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        // saved before the player is moved, so a crash inside still finds the door on load
        self.state.viewing = Some(Viewing {
            id: id.to_string(),
            door,
        });
        self.save_state();
        let accepted = host.enter_interior(&interior);
        match (accepted, accepted.then(|| host.move_state())) {
            (true, Some(MoveState::Busy)) => {
                // the game moves the player over the next frames; `tick` sees the end
                self.moving = Some(PendingMove::View { id: id.to_string() });
                Ok(())
            }
            (true, Some(MoveState::Failed)) | (false, _) => {
                self.state.viewing = None;
                self.save_state();
                self.refuse(host, Refusal::DoorFailed);
                Err(Refusal::DoorFailed)
            }
            _ => {
                self.viewing_started(host, id);
                Ok(())
            }
        }
    }

    fn viewing_started(&mut self, host: &mut dyn Host, id: &str) {
        let name = self.name(id);
        self.say(host, Msg::Viewing { name });
    }

    /// Entering failed after it started: a player who still ended up inside keeps the viewing
    /// (so the menu can bring them out); otherwise the viewing is dropped.
    fn viewing_failed(&mut self, host: &mut dyn Host, id: &str) {
        let inside = self
            .catalog
            .get(id)
            .and_then(|p| p.interior.clone())
            .is_some_and(|i| host.player_in_interior(&i));
        if inside {
            self.viewing_started(host, id);
            return;
        }
        if self.state.viewing.as_ref().is_some_and(|v| v.id == id) {
            self.state.viewing = None;
            self.save_state();
        }
        self.refuse(host, Refusal::DoorFailed);
    }

    fn viewing_left(&mut self, host: &mut dyn Host) {
        let Some(v) = self.state.viewing.take() else {
            return;
        };
        self.save_state();
        let name = self.name(&v.id);
        self.say(host, Msg::ViewingEnded { name });
    }

    /// Ends a viewing: the player is put back at the remembered door. `false` if there was no
    /// viewing or the game could not move the player (the viewing then stays, to try again).
    /// With a game that moves the player over several frames, `true` means the move started; the
    /// viewing ends when `tick` sees it done.
    pub fn leave_view(&mut self, host: &mut dyn Host) -> bool {
        let Some(v) = self.state.viewing.clone() else {
            return false;
        };
        if self.moving.is_some() {
            self.refuse(host, Refusal::Moving);
            return false;
        }
        let accepted = host.leave_interior(v.door);
        match (accepted, accepted.then(|| host.move_state())) {
            (true, Some(MoveState::Busy)) => {
                self.moving = Some(PendingMove::LeaveView);
                true
            }
            (true, Some(MoveState::Failed)) | (false, _) => {
                self.refuse(host, Refusal::DoorFailed);
                false
            }
            _ => {
                self.viewing_left(host);
                true
            }
        }
    }

    /// After loading: a viewing that was still open (a crash, a reload) ends at the door, also
    /// when the property is no longer in the catalog. Returns true if there was one.
    ///
    /// The player is only moved if they are still inside (or the property is gone from the
    /// catalog, so that cannot be checked); a stale viewing of a player outside is just cleared.
    /// If the game cannot move the player now, the viewing stays and a later call tries again
    /// (the player is told once). Returns true when the viewing was resolved.
    pub fn restore_after_load(&mut self, host: &mut dyn Host) -> bool {
        // the game forgets switched interior sets with a load: set every home's up again
        self.furnish_here = None;
        let homes: Vec<String> = self
            .state
            .improvements
            .iter()
            .map(|i| i.id.clone())
            .collect();
        for id in homes {
            self.reapply_furnishing(host, &id);
        }
        let Some(v) = self.state.viewing.clone() else {
            return false;
        };
        if self.moving.is_some() {
            return false; // a move is under way; `tick` finishes it
        }
        let inside = match self.catalog.get(&v.id).map(|p| p.interior.clone()) {
            Some(Some(interior)) => host.player_in_interior(&interior),
            Some(None) => false,
            None => true,
        };
        if inside {
            let accepted = host.leave_interior(v.door);
            let state = accepted.then(|| host.move_state());
            if state == Some(MoveState::Busy) {
                self.moving = Some(PendingMove::Restore);
                return false;
            }
            if !accepted || state == Some(MoveState::Failed) {
                if !self.restore_warned {
                    self.restore_warned = true;
                    self.refuse(host, Refusal::DoorFailed);
                }
                return false;
            }
        }
        self.restore_warned = false;
        self.state.viewing = None;
        self.save_state();
        true
    }

    /// Rents a property: the deposit is charged now, the rent comes with the monthly bills.
    pub fn rent(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let available = host.available_money();
        let progress = host.progress_percent();
        let plan: Rental =
            match self
                .state
                .prepare_rent(&self.catalog, &self.options, id, progress, available)
            {
                Ok(p) => p,
                Err(r) => {
                    self.refuse(host, r.clone());
                    return Err(r);
                }
            };
        if plan.deposit > 0 && !host.charge(plan.deposit) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NotEnoughMoney {
                needed: plan.deposit,
                available,
            });
        }
        let month = host.today().map_or(0, |d| d.month_index());
        let (name, rent, deposit) = (self.name(id), plan.rent, plan.deposit);
        self.state.commit_rent(plan, month);
        self.end_viewing_of(id);
        self.say(
            host,
            Msg::Rented {
                name,
                rent,
                deposit,
            },
        );
        self.after_money_change(host);
        Ok(())
    }

    /// Ends a lease at any time: the deposit comes back minus open rents.
    pub fn end_lease(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let end = match self.state.prepare_end_lease(id) {
            Ok(e) => e,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if end.refund > 0 && !host.credit(end.refund) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NothingToDo);
        }
        self.state.commit_end_lease(&end);
        let name = self.name(id);
        self.say(
            host,
            Msg::LeaseEnded {
                name,
                refund: end.refund,
            },
        );
        self.sweep_to_custody(host);
        self.after_money_change(host);
        Ok(())
    }

    /// The property is lost (`payout` is `Some` for an owner's forced sale): a player inside is
    /// put in front of the door, the player's cars in its parking zones are moved there too, and
    /// those the game cannot move stay where they are, with a notice.
    fn evict(&mut self, host: &mut dyn Host, id: &str, payout: Option<i64>) {
        let name = self.name(id);
        self.put_outside(host, id);
        match payout {
            Some(payout) => self.say(host, Msg::ForcedSale { name, payout }),
            None => self.say(host, Msg::Evicted { name }),
        }
    }

    /// A player inside the property is put in front of the door; the player's cars in its parking
    /// zones are moved to the entrance, and those the game cannot move stay, with a notice.
    /// Returns false if the player is still inside.
    fn put_outside(&mut self, host: &mut dyn Host, id: &str) -> bool {
        let name = self.name(id);
        let mut outside = true;
        if let Some(p) = self.catalog.get(id).cloned() {
            if let Some(interior) = &p.interior {
                if host.player_in_interior(interior) {
                    outside = self.moving.is_none() && host.leave_interior(p.outside());
                    match outside.then(|| host.move_state()) {
                        // started; a failure is told when `tick` sees it
                        Some(MoveState::Busy) => self.moving = Some(PendingMove::Outside),
                        Some(MoveState::Failed) => outside = false,
                        _ => {}
                    }
                }
            }
            if !p.zones.is_empty() {
                let vehicles = host.tracked_vehicles();
                let left = parking::parked_keys(&p, &vehicles)
                    .into_iter()
                    .filter(|key| !host.move_vehicle(*key, p.entrance))
                    .count() as u32;
                if left > 0 {
                    self.say(host, Msg::CarsLeftBehind { name, count: left });
                }
            }
        }
        outside
    }

    /// Credits the payout of a prepared forced sale, then records it and evicts. If the game
    /// refuses the credit the property stays (nothing is lost) and the sale is retried on the
    /// next tick; the player is told once. Returns true when the sale went through.
    fn finish_forced_sale(&mut self, host: &mut dyn Host, id: &str, payout: i64) -> bool {
        if payout > 0 && !host.credit(payout) {
            if !self.payout_pending.iter().any(|x| x == id) {
                self.payout_pending.push(id.to_string());
                let name = self.name(id);
                self.say(host, Msg::PayoutPending { name });
            }
            return false;
        }
        self.payout_pending.retain(|x| x != id);
        self.state.commit_forced_sale(id);
        // the payout is credited: saved as sold before the game moves the player or the cars
        self.save_state();
        self.evict(host, id, Some(payout));
        true
    }

    fn do_work(&mut self, host: &mut dyn Host, work: Result<Work, Refusal>) -> Result<(), Refusal> {
        let work = match work {
            Ok(w) => w,
            Err(r) => {
                self.refuse(host, r.clone());
                return Err(r);
            }
        };
        if !host.charge(work.cost) {
            self.say(host, Msg::ChargeFailed);
            return Err(Refusal::NotEnoughMoney {
                needed: work.cost,
                available: 0,
            });
        }
        self.state.commit_work(&work);
        let name = self.name(&work.id);
        match work.kind {
            WorkKind::Upgrade(u) => self.say(
                host,
                Msg::Upgraded {
                    name,
                    upgrade: u.to_string(),
                },
            ),
            WorkKind::Renovation => self.say(host, Msg::Renovated { name }),
        }
        self.after_money_change(host);
        Ok(())
    }

    pub fn upgrade(&mut self, host: &mut dyn Host, id: &str, upgrade: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        if catalog::upgrade(upgrade).is_none() {
            self.refuse(host, Refusal::UnknownUpgrade);
            return Err(Refusal::UnknownUpgrade);
        }
        let available = host.available_money();
        let work = self
            .state
            .prepare_upgrade(&self.catalog, id, upgrade, available);
        self.do_work(host, work)
    }

    pub fn renovate(&mut self, host: &mut dyn Host, id: &str) -> Result<(), Refusal> {
        if self.frozen {
            return Ok(());
        }
        let available = host.available_money();
        let work = self.state.prepare_renovation(&self.catalog, id, available);
        self.do_work(host, work)
    }

    /// The player stands at this home (the same test as [`Controller::home_here`]).
    fn at_home(&self, host: &mut dyn Host, id: &str) -> bool {
        let pos = host
            .player_position()
            .filter(|p| p.iter().all(|v| v.is_finite()));
        self.is_home(id)
            && self
                .catalog
                .get(id)
                .is_some_and(|p| at_property(host, p, pos))
    }

    /// Upgrades and furnishing are possible: switched on, no viewing, a held home the player is at.
    fn check_upgrade_home(&self, host: &mut dyn Host, id: &str) -> Result<(), UpgradeRefusal> {
        if self.frozen || !self.options.upgrades_enabled {
            return Err(UpgradeRefusal::Off);
        }
        if self.state.viewing.is_some() {
            return Err(UpgradeRefusal::Viewing);
        }
        if !self.is_home(id) {
            return Err(UpgradeRefusal::NotHeld);
        }
        if !self.at_home(host, id) {
            return Err(UpgradeRefusal::NotAtHome);
        }
        Ok(())
    }

    fn upgrade_refused<T>(
        &mut self,
        host: &mut dyn Host,
        r: UpgradeRefusal,
    ) -> Result<T, UpgradeRefusal> {
        self.say(host, Msg::UpgradeRefused(r.clone()));
        Err(r)
    }

    /// Fits the next level of an upgrade at the home the player is at. The game charges first;
    /// only then the level is recorded. Never refunded. Returns the level reached.
    pub fn upgrade_level(
        &mut self,
        host: &mut dyn Host,
        id: &str,
        kind: UpgradeKind,
    ) -> Result<u8, UpgradeRefusal> {
        let checked = self.check_upgrade_home(host, id).and_then(|()| {
            let available = host.available_money();
            self.state
                .prepare_level(&self.catalog, &self.options, id, kind, available)
        });
        let plan = match checked {
            Ok(p) => p,
            Err(r) => return self.upgrade_refused(host, r),
        };
        if !host.charge(plan.cost) {
            return self.upgrade_refused(host, UpgradeRefusal::ChargeFailed);
        }
        self.state.commit_level(&plan);
        let name = self.name(id);
        self.say(
            host,
            Msg::LevelFitted {
                name,
                kind,
                level: plan.level,
            },
        );
        self.after_money_change(host);
        Ok(plan.level)
    }

    /// Buys a furnishing set of the home the player is at (the game charges first), then asks
    /// the game to set it up. A set the game cannot set up now stays bought and switched off.
    pub fn buy_furnishing(
        &mut self,
        host: &mut dyn Host,
        id: &str,
        set: &str,
    ) -> Result<(), UpgradeRefusal> {
        let checked = self.check_upgrade_home(host, id).and_then(|()| {
            let available = host.available_money();
            self.state.prepare_set(&self.catalog, id, set, available)
        });
        let cost = match checked {
            Ok(c) => c,
            Err(r) => return self.upgrade_refused(host, r),
        };
        if cost > 0 && !host.charge(cost) {
            return self.upgrade_refused(host, UpgradeRefusal::ChargeFailed);
        }
        self.state.commit_set(id, set);
        let on = host.set_furnishing(id, set, true);
        if on {
            self.state.record_set_active(id, set, true);
        }
        let (name, set_name) = (self.name(id), set.to_string());
        self.say(
            host,
            if on {
                Msg::SetBought {
                    name,
                    set: set_name,
                }
            } else {
                Msg::SetBoughtInactive {
                    name,
                    set: set_name,
                }
            },
        );
        if cost > 0 {
            self.after_money_change(host);
        } else {
            self.save_state();
        }
        Ok(())
    }

    /// Switches a bought furnishing set of the home the player is at on or off. If the game does
    /// not do it, nothing changes.
    pub fn switch_furnishing(
        &mut self,
        host: &mut dyn Host,
        id: &str,
        set: &str,
        active: bool,
    ) -> Result<(), UpgradeRefusal> {
        let checked = self.check_upgrade_home(host, id).and_then(|()| {
            let p = self.catalog.get(id).ok_or(UpgradeRefusal::NotHeld)?;
            let none = super::upgrades::Improvements::default();
            let imp = self.state.improvements(id).unwrap_or(&none);
            super::upgrades::check_switch_set(p, imp, set)
        });
        if let Err(r) = checked {
            return self.upgrade_refused(host, r);
        }
        if !host.set_furnishing(id, set, active) {
            return self.upgrade_refused(host, UpgradeRefusal::GameRefused);
        }
        self.state.record_set_active(id, set, active);
        let set = set.to_string();
        self.say(host, Msg::SetSwitched { set, active });
        self.save_state();
        Ok(())
    }

    /// Sets up the switched-on furnishing of a held home again (after a load or on arrival). A
    /// set the game refuses stays switched on in the mod's state; the player is told once.
    fn reapply_furnishing(&mut self, host: &mut dyn Host, id: &str) {
        if !self.state.holds(id) {
            return;
        }
        // only sets the catalog still names: the game cannot set up a dropped one
        let Some(p) = self.catalog.get(id) else {
            return;
        };
        let active: Vec<String> = self
            .state
            .improvements(id)
            .map(|i| i.active.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| super::upgrades::set_cost(p, s).is_some())
            .collect();
        if active.is_empty() {
            return;
        }
        let mut all = true;
        for set in &active {
            all &= host.set_furnishing(id, set, true);
        }
        if all {
            self.furnish_warned.retain(|x| x != id);
        } else if !self.furnish_warned.iter().any(|x| x == id) {
            self.furnish_warned.push(id.to_string());
            let name = self.name(id);
            self.say(host, Msg::FurnishingNotSetUp { name });
        }
    }

    /// Sleep at one of the player's own properties until `target` (hour, minute): skips the time,
    /// then saves the game.
    pub fn sleep_until(
        &mut self,
        host: &mut dyn Host,
        target: (u32, u32),
        allow_partial: bool,
    ) -> bool {
        if self.frozen {
            return false;
        }
        let here = self.property_here(host);
        if !here
            .as_deref()
            .is_some_and(|id| self.state.owned(id).is_some())
        {
            self.say(host, Msg::NotAtAProperty);
            return false;
        }
        let Some(now) = host.clock() else {
            return false;
        };
        let (real, calm) = (host.real_seconds(), host.is_calm());
        match skip::plan(
            &self.options,
            now,
            target,
            real,
            self.last_skip,
            calm,
            allow_partial,
        ) {
            Err(r) => {
                self.say(host, Msg::SkipRefused(r));
                false
            }
            Ok(plan) => {
                if !host.add_time(plan.hours, plan.minutes) {
                    self.say(host, Msg::SaveFailed);
                    return false;
                }
                self.last_skip = Some(real);
                self.say(
                    host,
                    Msg::Slept {
                        hours: plan.hours,
                        minutes: plan.minutes,
                    },
                );
                let saved = host.autosave();
                self.say(host, if saved { Msg::Saved } else { Msg::SaveFailed });
                true
            }
        }
    }

    /// The home the player holds (owned or rented) and is at: near its entrance or door spot,
    /// inside its interior bounds, or inside its interior as the game reports it. A property the
    /// bank is selling (a pending forced sale) is no longer a home.
    pub fn home_here(&self, host: &mut dyn Host) -> Option<String> {
        let pos = host
            .player_position()
            .filter(|p| p.iter().all(|v| v.is_finite()));
        let held = self
            .catalog
            .properties
            .iter()
            .filter(|p| self.is_home(&p.id));
        for p in held {
            if at_property(host, p, pos) {
                return Some(p.id.clone());
            }
        }
        None
    }

    /// Owned (and not being sold by the bank) or leased.
    fn is_home(&self, id: &str) -> bool {
        let owned = self.state.owned(id).is_some() && !self.state.in_forced_sale(id);
        owned || self.state.lease(id).is_some()
    }

    /// The homes fast travel can reach (held, with a door spot), in catalog order: id, name and
    /// whole metres from the player (if the position is known).
    pub fn travel_targets(&self, host: &mut dyn Host) -> Vec<(String, String, Option<u32>)> {
        let pos = host.player_position();
        self.catalog
            .properties
            .iter()
            .filter(|p| self.is_home(&p.id))
            .filter_map(|p| {
                let door = p.door?;
                let metres = pos.and_then(|at| travel::metres(at, door));
                Some((p.id.clone(), p.name.clone(), metres))
            })
            .collect()
    }

    fn check_travel(
        &self,
        host: &mut dyn Host,
        id: &str,
    ) -> Result<([f32; 3], Option<i64>), TravelRefusal> {
        if self.frozen || !self.options.fast_travel_enabled {
            return Err(TravelRefusal::Off);
        }
        if self.moving.is_some() {
            return Err(TravelRefusal::Moving);
        }
        if self.state.viewing.is_some() {
            return Err(TravelRefusal::Viewing);
        }
        if !host.calm() {
            return Err(TravelRefusal::NotCalm);
        }
        let p = self
            .catalog
            .get(id)
            .filter(|_| self.is_home(id))
            .ok_or(TravelRefusal::NotHeld)?;
        let door = p.door.ok_or(TravelRefusal::NoDoorSpot)?;
        let pos = host
            .player_position()
            .filter(|p| p.iter().all(|v| v.is_finite()));
        if at_property(host, p, pos) {
            return Err(TravelRefusal::AlreadyThere);
        }
        let inside = self.catalog.properties.iter().any(|q| {
            q.interior
                .as_deref()
                .is_some_and(|i| host.player_in_interior(i))
        });
        if inside || host.in_any_interior() {
            return Err(TravelRefusal::Inside);
        }
        let now = host.clock().map(|c| c.minute_index());
        if self.options.fast_travel_cooldown_minutes > 0 {
            let now = now.ok_or(TravelRefusal::NoClock)?;
            let minutes = travel::cooldown_left(&self.options, self.state.last_travel, now);
            if minutes > 0 {
                return Err(TravelRefusal::TooSoon { minutes });
            }
        }
        Ok((door, now))
    }

    /// Fast travel to the door spot of another held home. The fare is charged first; if the game
    /// then does not move the player, the fare is credited back (and a failed refund is
    /// reported). The trip time is kept for the cooldown.
    pub fn travel(&mut self, host: &mut dyn Host, id: &str) -> Result<(), TravelRefusal> {
        let (door, now) = match self.check_travel(host, id) {
            Ok(x) => x,
            Err(r) => {
                self.say(host, Msg::TravelRefused(r));
                return Err(r);
            }
        };
        let fare = travel::cost(&self.options);
        if fare > 0 && !host.charge(fare) {
            self.say(host, Msg::TravelRefused(TravelRefusal::ChargeFailed));
            return Err(TravelRefusal::ChargeFailed);
        }
        // owed back until the trip is done: a crash or a load during the move cannot lose it
        let held = self.hold_fare(fare);
        let accepted = host.travel_to(door);
        match (accepted, accepted.then(|| host.move_state())) {
            (true, Some(MoveState::Busy)) => {
                // the fare stays charged while the game moves the player; a failure refunds it
                self.moving = Some(PendingMove::Travel {
                    id: id.to_string(),
                    fare,
                    now,
                    held,
                });
                Ok(())
            }
            (true, Some(MoveState::Failed)) | (false, _) => {
                self.travel_failed(host, fare, held);
                Err(TravelRefusal::GameRefused)
            }
            _ => {
                self.travel_done(host, id, fare, now, held);
                Ok(())
            }
        }
    }

    /// Writes a charged fare to the file as owed back (retried by every tick once no move runs);
    /// returns the part that was added (the total is capped).
    fn hold_fare(&mut self, fare: i64) -> i64 {
        if fare <= 0 {
            return 0;
        }
        let before = self.state.refund_pending;
        self.state.refund_pending = before.saturating_add(fare).min(persist::MAX_REFUND_PENDING);
        self.save_state();
        self.state.refund_pending - before
    }

    /// The trip is over: the fare is no longer owed back by it.
    fn release_fare(&mut self, held: i64) {
        self.state.refund_pending = (self.state.refund_pending - held).max(0);
    }

    /// The game did not move the player: the fare goes back (or is kept to be paid back).
    fn travel_failed(&mut self, host: &mut dyn Host, fare: i64, held: i64) {
        if fare > 0 && host.credit(fare) {
            self.release_fare(held);
            self.save_state();
        } else if fare > 0 {
            // kept and retried by every tick, so the fare is never lost
            self.say(host, Msg::TravelRefundFailed { amount: fare });
        }
        self.say(host, Msg::TravelRefused(TravelRefusal::GameRefused));
    }

    fn travel_done(
        &mut self,
        host: &mut dyn Host,
        id: &str,
        fare: i64,
        now: Option<i64>,
        held: i64,
    ) {
        self.release_fare(held);
        if now.is_some() {
            self.state.last_travel = now;
        }
        let name = self.name(id);
        self.say(host, Msg::Travelled { name, fare });
        if fare > 0 {
            self.after_money_change(host);
        } else {
            self.save_state();
        }
    }

    /// Checks a rest: the hours the clock moves, the recovery level (0: none) and the clock now.
    fn plan_rest(
        &self,
        host: &mut dyn Host,
        target: RestTarget,
    ) -> Result<(u32, u8, Clock), RestRefusal> {
        if !self.options.time_skip_enabled {
            return Err(RestRefusal::Off);
        }
        if self.state.viewing.is_some() {
            return Err(RestRefusal::Viewing);
        }
        let id = self.home_here(host).ok_or(RestRefusal::NotAtHome)?;
        if !host.calm() {
            return Err(RestRefusal::NotCalm);
        }
        let now = host.clock().ok_or(RestRefusal::GameRefused)?;
        let hours = rest::hours(&self.options, now, target)?;
        let level = if self.options.rest_effect_enabled {
            self.state.rest_level(&self.catalog, &id)
        } else {
            0
        };
        Ok((hours, level, now))
    }

    /// Rest or wait at a home the player owns or rents: the game moves the clock forward, then
    /// gives the recovery effect of the house. Costs nothing; the monthly bills of a month end
    /// it crosses are run once by the normal tick, right after. Returns the hours skipped.
    pub fn rest(&mut self, host: &mut dyn Host, target: RestTarget) -> Result<u32, RestRefusal> {
        if self.frozen {
            return Err(RestRefusal::Off);
        }
        let (hours, level, before) = match self.plan_rest(host, target) {
            Ok(x) => x,
            Err(r) => {
                self.say(host, Msg::RestRefused(r));
                return Err(r);
            }
        };
        // a game that says yes but did not move the clock gave no rest either
        let moved = host.skip_time(hours)
            && host
                .clock()
                .is_some_and(|after| moment(after) > moment(before));
        if !moved {
            self.say(host, Msg::RestRefused(RestRefusal::GameRefused));
            return Err(RestRefusal::GameRefused);
        }
        let rested = level > 0 && host.apply_rest(level);
        self.say(
            host,
            Msg::Rested {
                hours,
                level: if rested { level } else { 0 },
            },
        );
        if level > 0 && !rested {
            self.say(host, Msg::RestNoEffect);
        }
        self.tick(host);
        Ok(hours)
    }

    /// Save the game from one of the player's own properties.
    pub fn save_game(&mut self, host: &mut dyn Host) -> bool {
        let here = self.property_here(host);
        if !here
            .as_deref()
            .is_some_and(|id| self.state.owned(id).is_some())
        {
            self.say(host, Msg::NotAtAProperty);
            return false;
        }
        self.save_state();
        let ok = host.autosave();
        self.say(host, if ok { Msg::Saved } else { Msg::SaveFailed });
        ok
    }

    /// Credits a fast-travel fare whose refund the game refused earlier (or of a trip a crash
    /// cut short); silent until it works, and never while a move runs.
    fn retry_refund(&mut self, host: &mut dyn Host) {
        let amount = self.state.refund_pending;
        if amount > 0 && self.moving.is_none() && host.credit(amount) {
            self.state.refund_pending = 0;
            self.say(host, Msg::TravelRefunded { amount });
            self.save_state();
        }
    }

    /// Moves the stashes of homes the player no longer holds into custody and says so. Returns
    /// true if anything moved.
    fn sweep_to_custody(&mut self, host: &mut dyn Host) -> bool {
        // upgrades and furnishing stay with the house; its sets are switched off (best effort)
        let gone = self.state.sweep_improvements();
        let dropped = !gone.is_empty();
        for imp in gone {
            for set in &imp.active {
                let _ = host.set_furnishing(&imp.id, set, false);
            }
            self.furnish_warned.retain(|x| *x != imp.id);
        }
        let (moved, refused) = self.state.sweep_to_custody();
        for id in &moved {
            let name = self.name(id);
            self.say(host, Msg::GoodsInCustody { name });
        }
        for id in refused {
            if !self.custody_full_warned.contains(&id) {
                let name = self.name(&id);
                self.say(host, Msg::CustodyFull { name });
                self.custody_full_warned.push(id);
            }
        }
        dropped || !moved.is_empty()
    }

    /// The home whose stash the player may use now.
    fn storage_home(&self, host: &mut dyn Host) -> Result<String, StorageRefusal> {
        if self.frozen || !self.options.storage_enabled {
            return Err(StorageRefusal::Off);
        }
        if self.state.viewing.is_some() {
            return Err(StorageRefusal::Viewing);
        }
        self.home_here(host).ok_or(StorageRefusal::NotAtHome)
    }

    /// The home the player is at, with what its stash holds and can hold (for the menu).
    pub fn storage_here(
        &self,
        host: &mut dyn Host,
    ) -> Result<(String, storage::Goods, storage::Capacity), StorageRefusal> {
        let id = self.storage_home(host)?;
        let goods = self.state.stash(&id).cloned().unwrap_or_default();
        let cap = self.state.stash_capacity(&self.catalog, &id);
        Ok((id, goods, cap))
    }

    fn storage_refused<T>(
        &mut self,
        host: &mut dyn Host,
        r: StorageRefusal,
    ) -> Result<T, StorageRefusal> {
        self.say(host, Msg::StorageRefused(r.clone()));
        Err(r)
    }

    /// Puts `count` of `item` from the player into the stash of the home the player is at: the
    /// game takes it from the player first; only then the stash records it.
    pub fn store_item(
        &mut self,
        host: &mut dyn Host,
        item: &str,
        count: u32,
    ) -> Result<(), StorageRefusal> {
        let checked = self.storage_here(host).and_then(|(id, goods, cap)| {
            storage::check_store_item(&goods, cap, item, count)?;
            let have = host.item_count(item);
            if have < count {
                return Err(StorageRefusal::NotCarried { have });
            }
            Ok(id)
        });
        let id = match checked {
            Ok(id) => id,
            Err(r) => return self.storage_refused(host, r),
        };
        if !host.take_item(item, count) {
            return self.storage_refused(host, StorageRefusal::GameRefused);
        }
        self.state
            .with_stash(&id, |g| storage::commit_store_item(g, item, count));
        let item = item.to_string();
        self.say(host, Msg::ItemStored { item, count });
        self.after_storage_change(host);
        Ok(())
    }

    /// Gives `count` of `item` from the stash to the player: the game gives it first; only then
    /// the stash lets it go.
    pub fn take_item(
        &mut self,
        host: &mut dyn Host,
        item: &str,
        count: u32,
    ) -> Result<(), StorageRefusal> {
        let checked = self.storage_here(host).and_then(|(id, goods, _)| {
            storage::check_take_item(&goods, item, count)?;
            Ok(id)
        });
        let id = match checked {
            Ok(id) => id,
            Err(r) => return self.storage_refused(host, r),
        };
        if !host.give_item(item, count) {
            return self.storage_refused(host, StorageRefusal::GameRefused);
        }
        self.state
            .with_stash(&id, |g| storage::commit_take_item(g, item, count));
        let item = item.to_string();
        self.say(host, Msg::ItemTaken { item, count });
        self.after_storage_change(host);
        Ok(())
    }

    /// Puts `amount` dollars in the safe (`None`: as much as the player has and the safe takes).
    /// The game charges the player first. Returns the amount stored.
    pub fn store_cash(
        &mut self,
        host: &mut dyn Host,
        amount: Option<i64>,
    ) -> Result<i64, StorageRefusal> {
        let checked = self.storage_here(host).and_then(|(id, goods, cap)| {
            let have = host.available_money().max(0);
            let room = (cap.safe - goods.cash).max(0);
            let amount = amount.unwrap_or(have.min(room));
            storage::check_store_cash(&goods, cap, amount)?;
            if amount > have {
                return Err(StorageRefusal::NotEnoughMoney { have });
            }
            Ok((id, amount))
        });
        let (id, amount) = match checked {
            Ok(x) => x,
            Err(r) => return self.storage_refused(host, r),
        };
        if !host.charge(amount) {
            return self.storage_refused(host, StorageRefusal::GameRefused);
        }
        self.state.with_stash(&id, |g| g.cash += amount);
        self.say(host, Msg::CashStored { amount });
        self.after_storage_change(host);
        Ok(amount)
    }

    /// Takes `amount` dollars out of the safe (`None`: all of it). The game credits the player
    /// first. Returns the amount taken.
    pub fn take_cash(
        &mut self,
        host: &mut dyn Host,
        amount: Option<i64>,
    ) -> Result<i64, StorageRefusal> {
        let checked = self.storage_here(host).and_then(|(id, goods, _)| {
            let amount = amount.unwrap_or(goods.cash);
            storage::check_take_cash(&goods, amount)?;
            Ok((id, amount))
        });
        let (id, amount) = match checked {
            Ok(x) => x,
            Err(r) => return self.storage_refused(host, r),
        };
        if !host.credit(amount) {
            return self.storage_refused(host, StorageRefusal::GameRefused);
        }
        self.state.with_stash(&id, |g| g.cash -= amount);
        self.say(host, Msg::CashTaken { amount });
        self.after_storage_change(host);
        Ok(amount)
    }

    /// Hands the goods in custody to the player, at any home the player holds (also with
    /// storage switched off: they are the player's). Each kind of item and the cash leave custody
    /// only when the game took them; the rest stays for later.
    pub fn claim_custody(&mut self, host: &mut dyn Host) -> Result<(), StorageRefusal> {
        let checked = if self.frozen {
            Err(StorageRefusal::Off)
        } else if self.state.viewing.is_some() {
            Err(StorageRefusal::Viewing)
        } else if self.state.custody.is_empty() {
            Err(StorageRefusal::NothingInCustody)
        } else if self.home_here(host).is_none() {
            Err(StorageRefusal::NotAtHome)
        } else {
            Ok(())
        };
        if let Err(r) = checked {
            return self.storage_refused(host, r);
        }
        let (mut kinds, mut cash) = (0u32, 0i64);
        for (item, count) in self.state.custody.items.clone() {
            if host.give_item(&item, count) {
                self.state.custody.take_all_of(&item);
                kinds += 1;
            }
        }
        let held = self.state.custody.cash;
        if held > 0 && host.credit(held) {
            self.state.custody.cash = 0;
            cash = held;
        }
        let left = &self.state.custody;
        let (left_kinds, left_cash) = (left.items.len() as u32, left.cash);
        if kinds == 0 && cash == 0 {
            return self.storage_refused(host, StorageRefusal::GameRefused);
        }
        self.say(host, Msg::CustodyClaimed { kinds, cash });
        if !self.state.custody.is_empty() {
            self.say(
                host,
                Msg::CustodyLeft {
                    kinds: left_kinds,
                    cash: left_cash,
                },
            );
        }
        self.after_storage_change(host);
        Ok(())
    }

    /// Call every now and then (once a second is plenty): lets game time pass in the rules.
    pub fn tick(&mut self, host: &mut dyn Host) {
        if self.frozen {
            return;
        }
        self.poll_move(host);
        self.retry_refund(host);
        let here = self.home_here(host);
        if here != self.furnish_here {
            if let Some(id) = &here {
                self.reapply_furnishing(host, id);
            }
            self.furnish_here = here;
        }
        let Some(today) = host.today() else { return };
        let mut changed = self.check_offer(host, days_from_civil(today));
        // forced sales prepared earlier whose payout did not go through yet
        let pending: Vec<String> = self
            .state
            .owned
            .iter()
            .filter(|o| self.state.in_forced_sale(&o.id))
            .map(|o| o.id.clone())
            .collect();
        for id in pending {
            let scale = self.value_scale(host);
            if let Some(payout) = self.state.prepare_forced_sale_at(&self.catalog, &id, scale) {
                changed |= self.finish_forced_sale(host, &id, payout);
            }
        }
        let before = self.state.last_month;
        let bills = self.state.advance(&self.catalog, &self.options, today);
        changed |= before != self.state.last_month;
        for mut bill in bills {
            if !self.state.still_due(&bill) {
                continue; // the property (or its loan) is gone since the batch was made
            }
            if bill.kind == BillKind::Loan {
                // a catch-up batch is made before any instalment is paid: charge what is due now
                if let Some(loan) = self.state.owned(&bill.id).and_then(|o| o.loan) {
                    bill.amount = loan.due();
                }
            }
            let paid = match bill.kind {
                BillKind::TenantIncome => host.credit(bill.amount),
                _ => host.charge(bill.amount),
            };
            let name = self.name(&bill.id);
            let had_loan = self.state.owned(&bill.id).is_some_and(|o| o.loan.is_some());
            match self.state.settle(&self.catalog, &bill, paid) {
                Settled::Booked => {
                    if bill.kind == BillKind::Loan
                        && had_loan
                        && self.state.owned(&bill.id).is_some_and(|o| o.loan.is_none())
                    {
                        self.say(host, Msg::LoanPaidOff { name });
                    }
                }
                Settled::Missed(n) if bill.kind == BillKind::Lease => {
                    self.say(host, Msg::LeaseMissed { name, in_a_row: n })
                }
                Settled::Missed(n) => self.say(host, Msg::MissedPayment { name, in_a_row: n }),
                Settled::Unpaid => {}
                Settled::ForcedSale { id, payout } => {
                    // the rules value it at neutral prices; the bank sells at the player's
                    let scale = self.value_scale(host);
                    let payout = self
                        .state
                        .prepare_forced_sale_at(&self.catalog, &id, scale)
                        .unwrap_or(payout);
                    self.finish_forced_sale(host, &id, payout);
                }
                Settled::Evicted { id } => self.evict(host, &id, None),
            }
            changed = true;
        }
        if let Some(from) = before {
            let now = today.month_index();
            for month in (from + 1).max(now - MAX_CATCH_UP + 1)..=now {
                self.roll_events(host, month);
                changed |= self.make_offer(host, month, days_from_civil(today));
            }
        }
        changed |= self.sweep_to_custody(host);
        if changed {
            self.save_state();
        }
    }

    /// Drops the offer when its home is gone or the bank is selling it, when it lapsed (the player
    /// is told) or when the clock went back to before it was made. True if it was dropped.
    fn check_offer(&mut self, host: &mut dyn Host, today: i64) -> bool {
        let Some(o) = self.state.offer.clone() else {
            return false;
        };
        let held = self.state.owned(&o.id).is_some() && !self.state.in_forced_sale(&o.id);
        if held && !o.lapsed_on(today) {
            return false;
        }
        self.state.offer = None;
        if held && o.lapsed_on(today) {
            let name = self.name(&o.id);
            self.say(host, Msg::OfferLapsed { name });
        }
        true
    }

    /// In January and July (with offers switched on) a buyer offers for one owned home. An offer
    /// a catch-up of months has already let lapse is not made at all. True if one was made.
    fn make_offer(&mut self, host: &mut dyn Host, month: i64, today: i64) -> bool {
        if !self.options.offers_enabled || !offers::is_offer_month(month) {
            return false;
        }
        let scale = self.value_scale(host);
        let homes: Vec<(String, i64)> = self
            .state
            .owned
            .iter()
            .filter(|o| !self.state.in_forced_sale(&o.id))
            .filter_map(|o| {
                let value = self.state.market_value(&self.catalog, &o.id, scale).ok()?;
                Some((o.id.clone(), value))
            })
            .collect();
        let Some(offer) = offers::make(month, &homes).filter(|o| o.open_on(today)) else {
            return false;
        };
        let (name, price, until) = (
            self.name(&offer.id),
            offer.price,
            civil_from_days(offer.expires),
        );
        self.state.offer = Some(offer);
        self.say(host, Msg::OfferMade { name, price, until });
        true
    }

    fn roll_events(&mut self, host: &mut dyn Host, month: i64) {
        let month_of_year = GameDate::from_month_index(month, 1).month;
        let ctx = host.event_context(month_of_year);
        let rivals: Vec<&str> = self.rivals.iter().map(String::as_str).collect();
        let list = events::roll_month(
            &self.state,
            &self.catalog,
            &self.options,
            month,
            &ctx,
            &rivals,
        );
        for event in list {
            let name = self.name(event.property());
            let cost = events::cost(&event);
            if cost > 0 && !host.charge(cost) {
                // the game took no money: the event does not happen at all (no notice, no
                // damage), rather than announcing a loss that did not take place
                continue;
            }
            events::apply(&mut self.state, &event);
            let msg = match &event {
                Event::Burglary { loss, .. } => Msg::Burglary { name, loss: *loss },
                Event::Raid { .. } => Msg::Raid { name },
                Event::GangAttack { .. } => Msg::GangAttack { name },
                Event::WeatherDamage { cost, .. } => Msg::Storm { name, cost: *cost },
                Event::Complaint { fine, .. } => Msg::Complaint { name, fine: *fine },
            };
            self.say(host, msg);
        }
    }
}

/// The player is at the property: within the entrance radius of its entrance or door spot,
/// inside its bounds, or inside its interior as the game reports it.
fn at_property(host: &mut dyn Host, p: &Property, pos: Option<[f32; 3]>) -> bool {
    let near = pos.is_some_and(|at| {
        distance(p.entrance, at) <= ENTRANCE_RADIUS
            || p.door.is_some_and(|d| distance(d, at) <= ENTRANCE_RADIUS)
            || p.bounds.is_some_and(|b| b.contains(at))
    });
    near || p
        .interior
        .as_deref()
        .is_some_and(|i| host.player_in_interior(i))
}

/// A clock reading in order: date, then minutes of the day.
fn moment(c: Clock) -> (GameDate, u32) {
    (c.date, c.minutes_of_day())
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::core::economy;
    use crate::core::state::Viewing;

    /// A game with a wallet, a clock and a place to stand.
    pub struct FakeHost {
        pub money: i64,
        pub date: GameDate,
        pub minutes: u32,
        pub position: [f32; 3],
        pub calm: bool,
        pub seconds: u64,
        pub saves: u32,
        pub refuse_charge: bool,
        pub refuse_save: bool,
        pub ctx: Context,
        pub notes: Vec<String>,
        /// The interior the player is in.
        pub interior: Option<String>,
        pub vehicles: Vec<Tracked>,
        pub refuse_enter: bool,
        pub refuse_move: bool,
        pub refuse_credit: bool,
        /// If set, `enter_interior` reads this file into `file_at_enter` (to see what was saved
        /// before the player was moved).
        pub watch_file: Option<PathBuf>,
        pub file_at_enter: Option<String>,
        /// Every vehicle move the mod asked for: (key, target, done).
        pub moves: Vec<(u32, [f32; 3], bool)>,
        pub refuse_skip: bool,
        /// `skip_time` says yes but the clock does not move.
        pub stuck_clock: bool,
        pub refuse_rest: bool,
        /// Every rest effect given (level).
        pub rests: Vec<u8>,
        /// What the player carries: (item id, count).
        pub inventory: Vec<(String, u32)>,
        pub refuse_take: bool,
        pub refuse_give: bool,
        /// The most of one item the player can carry (a fuller pocket refuses `give_item`).
        pub carry_limit: u32,
        pub refuse_travel: bool,
        /// Every trip the mod asked for (target).
        pub travels: Vec<[f32; 3]>,
        pub vehicle: bool,
        /// `clock` reports nothing (the game cannot tell the time).
        pub no_clock: bool,
        pub any_interior: bool,
        pub refuse_furnish: bool,
        /// `leave_interior` and `move_vehicle` panic, like a game that crashes mid-call.
        pub crash_on_move: bool,
        /// Every furnishing switch the mod asked for: (property, set, active, done).
        pub furnishing: Vec<(String, String, bool, bool)>,
        /// Moves of the player take several frames: they wait in `queued` until `finish_move`.
        pub async_moves: bool,
        pub queued: Option<FakeMove>,
        pub move_now: MoveState,
    }

    /// A move of the player a slow fake game has accepted but not done yet.
    #[derive(Clone, Debug, PartialEq)]
    pub enum FakeMove {
        Enter(String),
        Leave([f32; 3]),
        Travel([f32; 3]),
    }

    impl FakeHost {
        /// Ends the queued move: `ok` carries it out, otherwise nothing moves.
        pub fn finish_move(&mut self, ok: bool) {
            let Some(m) = self.queued.take() else {
                return;
            };
            if ok {
                match m {
                    FakeMove::Enter(i) => self.interior = Some(i),
                    FakeMove::Leave(d) => {
                        self.interior = None;
                        self.position = d;
                    }
                    FakeMove::Travel(p) => {
                        self.interior = None;
                        self.position = p;
                    }
                }
            }
            self.move_now = if ok {
                MoveState::Done
            } else {
                MoveState::Failed
            };
        }

        /// Queues a move (slow game) and says whether it was queued.
        fn queue(&mut self, m: FakeMove) -> bool {
            if !self.async_moves {
                return false;
            }
            self.queued = Some(m);
            self.move_now = MoveState::Busy;
            true
        }
    }

    impl FakeHost {
        pub fn carried(&self, item: &str) -> u32 {
            self.inventory
                .iter()
                .find(|(i, _)| i == item)
                .map_or(0, |(_, n)| *n)
        }
    }

    impl FakeHost {
        pub fn new() -> FakeHost {
            FakeHost {
                interior: None,
                vehicles: Vec::new(),
                refuse_enter: false,
                refuse_move: false,
                refuse_credit: false,
                watch_file: None,
                file_at_enter: None,
                moves: Vec::new(),
                refuse_skip: false,
                stuck_clock: false,
                refuse_rest: false,
                rests: Vec::new(),
                inventory: Vec::new(),
                refuse_take: false,
                refuse_give: false,
                carry_limit: 9_999,
                refuse_travel: false,
                travels: Vec::new(),
                vehicle: false,
                no_clock: false,
                any_interior: false,
                refuse_furnish: false,
                crash_on_move: false,
                furnishing: Vec::new(),
                async_moves: false,
                queued: None,
                move_now: MoveState::Idle,
                money: 10_000_000,
                date: GameDate::new(2026, 5, 10).unwrap(),
                minutes: 22 * 60,
                position: [9999.0, 9999.0, 0.0],
                calm: true,
                seconds: 1000,
                saves: 0,
                refuse_charge: false,
                refuse_save: false,
                ctx: Context::default(),
                notes: Vec::new(),
            }
        }
    }

    impl Host for FakeHost {
        fn available_money(&mut self) -> i64 {
            self.money
        }
        fn charge(&mut self, amount: i64) -> bool {
            if self.refuse_charge || amount > self.money {
                return false;
            }
            self.money -= amount;
            true
        }
        fn credit(&mut self, amount: i64) -> bool {
            if self.refuse_credit {
                return false;
            }
            self.money += amount;
            true
        }
        fn today(&mut self) -> Option<GameDate> {
            Some(self.date)
        }
        fn clock(&mut self) -> Option<Clock> {
            if self.no_clock {
                return None;
            }
            Some(Clock {
                date: self.date,
                hour: self.minutes / 60,
                minute: self.minutes % 60,
            })
        }
        fn add_time(&mut self, hours: u32, minutes: u32) -> bool {
            self.minutes += hours * 60 + minutes;
            while self.minutes >= 1440 {
                self.minutes -= 1440;
                self.date.day += 1;
                if self.date.day
                    > super::super::calendar::days_in_month(self.date.year, self.date.month)
                {
                    self.date.day = 1;
                    self.date.month += 1;
                    if self.date.month > 12 {
                        self.date.month = 1;
                        self.date.year += 1;
                    }
                }
            }
            true
        }
        fn autosave(&mut self) -> bool {
            if self.refuse_save {
                return false;
            }
            self.saves += 1;
            true
        }
        fn real_seconds(&mut self) -> u64 {
            self.seconds
        }
        fn is_calm(&mut self) -> bool {
            self.calm
        }
        fn progress_percent(&mut self) -> u32 {
            0
        }
        fn player_position(&mut self) -> Option<[f32; 3]> {
            Some(self.position)
        }
        fn event_context(&mut self, month_of_year: u32) -> Context {
            Context {
                month_of_year,
                ..self.ctx
            }
        }
        fn notify(&mut self, text: &str) {
            self.notes.push(text.to_string());
        }
        fn enter_interior(&mut self, interior: &str) -> bool {
            if let Some(p) = &self.watch_file {
                self.file_at_enter = std::fs::read_to_string(p).ok();
            }
            if self.refuse_enter {
                return false;
            }
            if self.queue(FakeMove::Enter(interior.to_string())) {
                return true;
            }
            self.interior = Some(interior.to_string());
            true
        }
        fn leave_interior(&mut self, door: [f32; 3]) -> bool {
            if self.crash_on_move {
                panic!("the game crashed while moving the player");
            }
            if self.refuse_enter {
                return false;
            }
            if self.queue(FakeMove::Leave(door)) {
                return true;
            }
            self.interior = None;
            self.position = door;
            true
        }
        fn player_in_interior(&mut self, interior: &str) -> bool {
            self.interior.as_deref() == Some(interior)
        }
        fn tracked_vehicles(&mut self) -> Vec<Tracked> {
            self.vehicles.clone()
        }
        fn move_vehicle(&mut self, key: u32, to: [f32; 3]) -> bool {
            if self.crash_on_move {
                panic!("the game crashed while moving a car");
            }
            let done = !self.refuse_move && self.vehicles.iter().any(|v| v.key == key);
            if done {
                for v in self.vehicles.iter_mut().filter(|v| v.key == key) {
                    v.pos = to;
                }
            }
            self.moves.push((key, to, done));
            done
        }
        fn skip_time(&mut self, hours_forward: u32) -> bool {
            !self.refuse_skip && (self.stuck_clock || self.add_time(hours_forward, 0))
        }
        fn calm(&self) -> bool {
            self.calm
        }
        fn apply_rest(&mut self, level: u8) -> bool {
            if self.refuse_rest {
                return false;
            }
            self.rests.push(level);
            true
        }
        fn item_count(&self, id: &str) -> u32 {
            self.carried(id)
        }
        fn take_item(&mut self, id: &str, count: u32) -> bool {
            if self.refuse_take || self.carried(id) < count {
                return false;
            }
            for (i, n) in self.inventory.iter_mut() {
                if i == id {
                    *n -= count;
                }
            }
            self.inventory.retain(|(_, n)| *n > 0);
            true
        }
        fn give_item(&mut self, id: &str, count: u32) -> bool {
            let total = self.carried(id).checked_add(count);
            if self.refuse_give || total.is_none_or(|t| t > self.carry_limit) {
                return false;
            }
            match self.inventory.iter_mut().find(|(i, _)| i == id) {
                Some((_, n)) => *n += count,
                None => self.inventory.push((id.to_string(), count)),
            }
            true
        }
        fn carried_items(&self) -> Vec<(String, u32)> {
            self.inventory.clone()
        }
        fn travel_to(&mut self, pos: [f32; 3]) -> bool {
            self.travels.push(pos);
            if self.refuse_travel {
                return false;
            }
            if self.queue(FakeMove::Travel(pos)) {
                return true;
            }
            self.position = pos;
            self.interior = None;
            true
        }
        fn in_vehicle(&self) -> bool {
            self.vehicle
        }
        fn in_any_interior(&self) -> bool {
            self.any_interior
        }
        fn set_furnishing(&mut self, property: &str, set: &str, active: bool) -> bool {
            let done = !self.refuse_furnish;
            self.furnishing
                .push((property.to_string(), set.to_string(), active, done));
            done
        }
        fn move_state(&mut self) -> MoveState {
            self.move_now
        }
    }

    pub fn controller(path: Option<PathBuf>) -> Controller {
        let (c, notes) = catalog::parse(catalog::SAMPLE);
        assert!(notes.is_empty());
        Controller::start(c, Options::default(), path, 77, vec![])
    }

    #[test]
    fn buying_charges_records_notifies_and_saves() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        assert_eq!(c.buy(&mut h, "bungalow_03", Payment::Cash), Ok(()));
        assert_eq!(h.money, 10_000_000 - 1_250_000);
        assert!(c.state.owned("bungalow_03").is_some());
        assert_eq!(h.saves, 1);
        assert!(
            h.notes[0].contains("Ocean View Bungalow") && h.notes[0].contains("$1,250,000"),
            "{:?}",
            h.notes
        );
        // not enough money: nothing is charged or recorded
        let mut poor = FakeHost {
            money: 1000,
            ..FakeHost::new()
        };
        let before = c.state.clone();
        assert!(matches!(
            c.buy(&mut poor, "villa_07", Payment::Cash),
            Err(Refusal::NotEnoughMoney { .. })
        ));
        assert_eq!((poor.money, &c.state), (1000, &before));
        assert!(poor.notes[0].contains("Not enough money"));
        // the game refuses the charge: the same
        let mut stubborn = FakeHost {
            refuse_charge: true,
            ..FakeHost::new()
        };
        assert!(c.buy(&mut stubborn, "villa_07", Payment::Cash).is_err());
        assert_eq!(&c.state, &before);
        assert!(stubborn.notes[0].contains("did not go through"));
    }

    #[test]
    fn selling_credits_the_net_and_a_larger_loan_leaves_nothing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.position = c.property("loft_01").unwrap().entrance;
        let money = h.money;
        c.sell(&mut h, "loft_01").unwrap();
        assert!(h.money > money && c.state.owned.is_empty());
        // financed with the smallest down payment: the loan is larger than the run-down house
        // fetches, so the sale settles the loan and the player gets nothing (but pays nothing)
        c.buy(
            &mut h,
            "fixer_09",
            Payment::Financed {
                down: 42_000,
                months: 120,
            },
        )
        .unwrap();
        h.position = c.property("fixer_09").unwrap().entrance;
        let q = c.sale_quote(&mut h, "fixer_09", None).unwrap();
        assert!(q.payoff + q.fee > q.value, "{q:?}");
        assert_eq!(q.net, 0);
        let money = h.money;
        c.sell(&mut h, "fixer_09").unwrap();
        assert_eq!(h.money, money, "nothing credited, nothing charged");
        assert!(c.state.owned.is_empty(), "the loan went with the house");
    }

    #[test]
    fn upgrades_and_renovation_cost_money_once() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "fixer_09", Payment::Cash).unwrap();
        let money = h.money;
        c.renovate(&mut h, "fixer_09").unwrap();
        assert_eq!(money - h.money, 6_300);
        assert_eq!(c.renovate(&mut h, "fixer_09"), Err(Refusal::NothingToDo));
        c.upgrade(&mut h, "fixer_09", "alarm_basic").unwrap();
        assert_eq!(
            c.upgrade(&mut h, "fixer_09", "alarm_basic"),
            Err(Refusal::AlreadyInstalled)
        );
        assert_eq!(
            c.upgrade(&mut h, "fixer_09", "moat"),
            Err(Refusal::UnknownUpgrade)
        );
    }

    #[test]
    fn sleeping_needs_an_own_property_at_hand_and_a_calm_player() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        h.position = c.property("loft_01").unwrap().entrance;
        assert!(
            !c.sleep_until(&mut h, (6, 0), false),
            "standing at a property that is not yours"
        );
        assert!(h
            .notes
            .last()
            .unwrap()
            .contains("not at one of your properties"));
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        let saves = h.saves;
        h.calm = false;
        assert!(!c.sleep_until(&mut h, (6, 0), false));
        assert!(h.notes.last().unwrap().contains("wanted"));
        h.calm = true;
        assert!(c.sleep_until(&mut h, (6, 0), false));
        assert_eq!(
            (h.minutes, h.date.day),
            (6 * 60, 11),
            "slept into the next morning"
        );
        assert_eq!(h.saves, saves + 1);
        assert!(
            h.notes.iter().any(|n| n.contains("slept for 8 h")),
            "{:?}",
            h.notes
        );
        assert!(!c.sleep_until(&mut h, (7, 0), false), "the cooldown");
        assert!(h.notes.last().unwrap().contains("wait"));
        h.position = [9999.0, 0.0, 0.0];
        h.seconds += 100;
        assert!(
            !c.sleep_until(&mut h, (7, 0), false),
            "away from every property"
        );
    }

    fn at_night(h: &mut FakeHost, y: i32, m: u32, d: u32) {
        h.date = GameDate::new(y, m, d).unwrap();
        h.minutes = 22 * 60;
    }

    #[test]
    fn resting_at_home_moves_the_clock_and_gives_the_house_level() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        h.minutes = 22 * 60 + 30;
        let money = h.money;
        assert_eq!(c.rest(&mut h, RestTarget::Until(6)), Ok(8));
        assert_eq!((h.minutes, h.date.day), (6 * 60 + 30, 11));
        assert_eq!(h.rests, vec![1], "a cheap loft rests at level 1");
        assert_eq!(h.money, money, "resting costs nothing");
        assert!(
            h.notes.iter().any(|n| n.contains("rested for 8 h")),
            "{:?}",
            h.notes
        );
        assert_eq!(c.rest(&mut h, RestTarget::Hours(3)), Ok(3), "no cooldown");
        assert_eq!(h.minutes, 9 * 60 + 30);
    }

    #[test]
    fn a_rented_home_counts_inside_by_bounds_or_by_interior() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = [-285.0, 435.0, 65.0]; // inside the made-up box, away from the entrance
        assert_eq!(c.home_here(&mut h).as_deref(), Some("villa_07"));
        assert_eq!(c.rest(&mut h, RestTarget::Hours(1)), Ok(1));
        assert_eq!(h.rests, vec![3], "an expensive villa rests at level 3");
        c.rent(&mut h, "penthouse_02").unwrap();
        h.position = [5000.0, 5000.0, 0.0];
        assert_eq!(c.home_here(&mut h), None);
        h.interior = Some("sample_penthouse_room".into());
        assert_eq!(c.home_here(&mut h).as_deref(), Some("penthouse_02"));
        h.interior = None;
        h.position = c.property("penthouse_02").unwrap().door.unwrap();
        assert_eq!(
            c.home_here(&mut h).as_deref(),
            Some("penthouse_02"),
            "the door spot"
        );
        h.position = [f32::NAN, 0.0, 0.0];
        assert_eq!(c.home_here(&mut h), None);
    }

    #[test]
    fn rest_is_refused_away_from_home_while_viewing_when_not_calm_or_switched_off() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        at_door(&c, &mut h, "loft_01");
        let clock = (h.date, h.minutes);
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(1)),
            Err(RestRefusal::NotAtHome),
            "not held"
        );
        assert!(h.notes.last().unwrap().contains("own or rent"));
        c.view(&mut h, "loft_01").unwrap();
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(1)),
            Err(RestRefusal::Viewing)
        );
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.calm = false;
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(1)),
            Err(RestRefusal::NotCalm)
        );
        assert!(h.notes.last().unwrap().contains("wanted"));
        h.calm = true;
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(13)),
            Err(RestRefusal::TooLong { max_hours: 12 })
        );
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(24 * 40)),
            Err(RestRefusal::TooLong { max_hours: 12 }),
            "several months at once are impossible"
        );
        c.options.time_skip_enabled = false;
        assert_eq!(c.rest(&mut h, RestTarget::Hours(1)), Err(RestRefusal::Off));
        assert_eq!((h.date, h.minutes), clock, "the clock never moved");
        assert!(h.rests.is_empty());
    }

    #[test]
    fn a_refused_skip_changes_nothing_and_a_refused_effect_still_passes_time() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        let (state, clock, money) = (c.state.clone(), (h.date, h.minutes), h.money);
        h.refuse_skip = true;
        assert_eq!(
            c.rest(&mut h, RestTarget::Until(6)),
            Err(RestRefusal::GameRefused)
        );
        assert_eq!(
            (&c.state, (h.date, h.minutes), h.money),
            (&state, clock, money)
        );
        assert!(h.rests.is_empty());
        assert!(h.notes.last().unwrap().contains("did not let time pass"));
        h.refuse_skip = false;
        h.refuse_rest = true;
        assert_eq!(c.rest(&mut h, RestTarget::Hours(2)), Ok(2));
        assert!(h.notes.last().unwrap().contains("had no effect"));
        h.refuse_rest = false;
        c.options.rest_effect_enabled = false;
        assert_eq!(c.rest(&mut h, RestTarget::Hours(2)), Ok(2));
        assert!(h.rests.is_empty(), "no effect asked for");
        assert!(h.notes.last().unwrap().contains("2 h passed"));
    }

    #[test]
    fn a_skip_the_game_reports_but_does_not_do_gives_no_rest() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        let (state, clock) = (c.state.clone(), (h.date, h.minutes));
        h.stuck_clock = true;
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(2)),
            Err(RestRefusal::GameRefused)
        );
        assert_eq!((&c.state, (h.date, h.minutes)), (&state, clock));
        assert!(h.rests.is_empty(), "no effect without time passing");
        assert!(h.notes.last().unwrap().contains("did not let time pass"));
    }

    #[test]
    fn a_home_in_a_pending_forced_sale_is_no_place_to_rest() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        c.state.owned[0].arrears = economy::GRACE_MONTHS + 1;
        assert!(c.state.in_forced_sale("loft_01"));
        let clock = (h.date, h.minutes);
        assert_eq!(c.home_here(&mut h), None);
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(1)),
            Err(RestRefusal::NotAtHome)
        );
        assert_eq!((h.date, h.minutes), clock);
        assert!(h.rests.is_empty());
    }

    #[test]
    fn a_house_with_rest_zero_gives_no_effect() {
        let mut c = controller(None);
        let text = catalog::SAMPLE.replace(
            "interior sample_loft_room\nusable yes\n",
            "interior sample_loft_room\nusable yes\nrest 0\n",
        );
        c.catalog = catalog::parse(&text).0;
        let mut h = FakeHost::new();
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        at_door(&c, &mut h, "loft_01");
        assert_eq!(c.rest(&mut h, RestTarget::Hours(1)), Ok(1));
        assert!(h.rests.is_empty());
    }

    #[test]
    fn a_rest_over_a_month_end_bills_that_month_exactly_once() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.events = crate::core::options::EventSwitches::NONE;
        at_night(&mut h, 2026, 5, 31);
        c.tick(&mut h);
        c.rent(&mut h, "loft_01").unwrap();
        let rent = c.state.lease("loft_01").unwrap().rent;
        at_door(&c, &mut h, "loft_01");
        let money = h.money;
        assert_eq!(c.rest(&mut h, RestTarget::Until(6)), Ok(8));
        assert_eq!((h.date.month, h.date.day), (6, 1));
        assert_eq!(money - h.money, rent, "June's rent, once");
        assert_eq!(
            c.state.last_month,
            Some(GameDate::new(2026, 6, 1).unwrap().month_index())
        );
        c.tick(&mut h);
        assert_eq!(money - h.money, rent, "the next tick bills nothing more");
        assert_eq!(c.rest(&mut h, RestTarget::Hours(6)), Ok(6));
        assert_eq!(
            money - h.money,
            rent,
            "a rest inside the month bills nothing"
        );
    }

    #[test]
    fn resting_in_arrears_is_allowed_and_the_month_it_crosses_can_evict() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.events = crate::core::options::EventSwitches::NONE;
        c.tick(&mut h);
        c.rent(&mut h, "loft_01").unwrap();
        h.refuse_charge = true;
        for m in 6..=8 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert_eq!(c.state.lease("loft_01").unwrap().arrears, 3);
        at_night(&mut h, 2026, 8, 31);
        at_door(&c, &mut h, "loft_01");
        assert_eq!(c.rest(&mut h, RestTarget::Hours(1)), Ok(1), "in arrears");
        assert!(c.state.lease("loft_01").is_some());
        assert_eq!(c.rest(&mut h, RestTarget::Until(6)), Ok(7));
        assert!(
            c.state.lease("loft_01").is_none(),
            "September's miss evicts"
        );
        assert!(
            h.notes.iter().any(|n| n.contains("evicted")),
            "{:?}",
            h.notes
        );
        assert_eq!(
            c.rest(&mut h, RestTarget::Hours(1)),
            Err(RestRefusal::NotAtHome),
            "no home any more"
        );
    }

    #[test]
    fn saving_from_a_property_is_only_possible_at_home() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.saves = 0;
        assert!(!c.save_game(&mut h), "not there");
        h.position = c.property("loft_01").unwrap().entrance;
        assert!(c.save_game(&mut h));
        assert_eq!(h.saves, 1);
        h.refuse_save = true;
        assert!(!c.save_game(&mut h));
        assert!(h.notes.last().unwrap().contains("not possible"));
    }

    #[test]
    fn game_months_bill_the_player_and_a_poor_player_loses_a_financed_home() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h); // sets the month
        c.buy(
            &mut h,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        )
        .unwrap();
        let money = h.money;
        h.date = GameDate::new(2026, 6, 10).unwrap();
        c.tick(&mut h);
        assert!(
            h.money < money,
            "the instalment and the running costs were charged"
        );
        h.refuse_charge = true;
        h.date = GameDate::new(2026, 7, 10).unwrap();
        c.tick(&mut h);
        assert!(
            c.state.owned("loft_01").is_some(),
            "a missed month is tolerated"
        );
        for m in 8..=9 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert!(
            c.state.owned("loft_01").is_some(),
            "three missed months are tolerated"
        );
        h.date = GameDate::new(2026, 10, 10).unwrap();
        c.tick(&mut h);
        assert!(
            c.state.owned.is_empty(),
            "lost after more than three missed payments"
        );
        assert!(
            h.notes.iter().any(|n| n.contains("missed"))
                && h.notes
                    .iter()
                    .any(|n| n.contains("The bank sold Downtown Loft")),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn rent_is_credited_and_events_roll_each_passed_month() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(&mut h, "bungalow_03", Payment::Cash).unwrap();
        c.state.let_to_tenant(&c.catalog, "bungalow_03").unwrap();
        h.ctx = Context {
            disturbance: 5,
            ..Context::default()
        };
        let money = h.money;
        h.date = GameDate::new(2026, 5 + 6, 10).unwrap();
        c.tick(&mut h);
        let spent = money - h.money;
        assert!(spent < 6 * 1125 + 5_000_000, "sanity");
        assert!(
            c.state.history.iter().map(|m| m.income).sum::<i64>() >= 6 * 4_375,
            "six months of rent booked"
        );
        assert!(
            h.notes.iter().any(|n| n.contains("complained")),
            "noisy living brings complaints: {:?}",
            h.notes
        );
    }

    fn at_door(c: &Controller, h: &mut FakeHost, id: &str) {
        let e = c.property(id).unwrap().entrance;
        h.position = [e[0] + 1.0, e[1], e[2]];
    }

    #[test]
    fn viewing_then_leaving_returns_to_the_door_and_costs_nothing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        at_door(&c, &mut h, "villa_07");
        let door = h.position;
        let (money, saves) = (h.money, h.saves);
        assert_eq!(c.view(&mut h, "villa_07"), Ok(()));
        assert_eq!(h.interior.as_deref(), Some("sample_villa_room"));
        assert_eq!(
            c.state.viewing,
            Some(Viewing {
                id: "villa_07".into(),
                door
            })
        );
        h.position = [0.0; 3]; // walking around inside
        assert!(c.leave_view(&mut h));
        assert_eq!((h.position, h.interior.as_deref()), (door, None));
        assert!(c.state.viewing.is_none());
        assert_eq!((h.money, h.saves), (money, saves), "no money, no game save");
        assert!(c.state.owned.is_empty() && c.state.leases.is_empty());
        assert!(h.notes.iter().any(|n| n.contains("Hillside Villa")));
    }

    #[test]
    fn viewing_needs_the_entrance_an_interior_and_a_willing_game() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        assert_eq!(
            c.view(&mut h, "villa_07"),
            Err(Refusal::NotAtEntrance),
            "far away"
        );
        let text = catalog::SAMPLE.replace("interior sample_villa_room\n", "");
        c.catalog = catalog::parse(&text).0;
        at_door(&c, &mut h, "villa_07");
        assert_eq!(c.view(&mut h, "villa_07"), Err(Refusal::NoInterior));
        let mut c = controller(None);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            h.position = [bad, 0.0, 0.0];
            assert_eq!(c.view(&mut h, "villa_07"), Err(Refusal::NotAtEntrance));
        }
        assert!(c.state.viewing.is_none());
        at_door(&c, &mut h, "villa_07");
        h.refuse_enter = true;
        assert_eq!(c.view(&mut h, "villa_07"), Err(Refusal::DoorFailed));
        assert!(c.state.viewing.is_none() && h.interior.is_none());
        assert!(!c.leave_view(&mut h), "nothing to leave");
    }

    #[test]
    fn an_unchecked_house_cannot_be_viewed() {
        let mut c = controller(None);
        let text = catalog::SAMPLE.replace(
            "interior sample_villa_room\nusable yes\n",
            "interior sample_villa_room\n",
        );
        c.catalog = catalog::parse(&text).0;
        let mut h = FakeHost::new();
        at_door(&c, &mut h, "villa_07");
        assert_eq!(c.view(&mut h, "villa_07"), Err(Refusal::NotChecked));
        assert!(c.state.viewing.is_none() && h.interior.is_none());
        assert!(h.notes.last().unwrap().contains("not been checked"));
    }

    #[test]
    fn eviction_puts_the_player_at_the_door_spot_of_a_doorless_house() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.rent(&mut h, "penthouse_02").unwrap();
        h.interior = Some("sample_penthouse_room".into());
        h.refuse_charge = true;
        for m in 6..=9 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert!(c.state.lease("penthouse_02").is_none(), "evicted");
        let p = c.property("penthouse_02").unwrap();
        assert_eq!(h.position, p.door.unwrap());
        assert_ne!(h.position, p.entrance);
    }

    #[test]
    fn the_viewing_is_saved_before_entering_and_undone_if_entering_fails() {
        let dir = std::env::temp_dir().join(format!("estates-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let (mut c, mut h) = (controller(Some(path.clone())), FakeHost::new());
        h.watch_file = Some(path.clone());
        at_door(&c, &mut h, "villa_07");
        c.view(&mut h, "villa_07").unwrap();
        assert!(
            h.file_at_enter
                .as_deref()
                .unwrap_or("")
                .contains("\nviewing villa_07 "),
            "saved before the player was moved"
        );
        c.leave_view(&mut h);
        h.refuse_enter = true;
        assert!(c.view(&mut h, "villa_07").is_err());
        assert!(c.state.viewing.is_none());
        assert!(
            controller(Some(path.clone())).state.viewing.is_none(),
            "rolled back on disk"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renting_charges_exactly_the_deposit_and_closes_the_viewing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        at_door(&c, &mut h, "loft_01");
        c.view(&mut h, "loft_01").unwrap();
        let inside = h.position;
        let money = h.money;
        assert_eq!(c.rent(&mut h, "loft_01"), Ok(()));
        let l = c.state.lease("loft_01").unwrap().clone();
        assert_eq!(money - h.money, l.deposit);
        assert_eq!(
            l.deposit,
            economy::deposit(economy::monthly_rent(350_000, c.options.running_costs))
        );
        assert!(c.state.viewing.is_none(), "the viewing is over");
        assert_eq!(
            (h.position, h.interior.as_deref()),
            (inside, Some("sample_loft_room")),
            "the player stays inside"
        );
        // a refused charge changes nothing
        let before = c.state.clone();
        let mut stubborn = FakeHost {
            refuse_charge: true,
            ..FakeHost::new()
        };
        assert!(c.rent(&mut stubborn, "boat_05").is_err());
        assert_eq!(c.state, before);
        assert!(stubborn.notes[0].contains("did not go through"));
        // ending the lease refunds the deposit
        let money = h.money;
        assert_eq!(c.end_lease(&mut h, "loft_01"), Ok(()));
        assert_eq!(h.money - money, l.deposit);
        assert!(c.state.leases.is_empty());
        assert_eq!(c.end_lease(&mut h, "loft_01"), Err(Refusal::NotRented));
    }

    #[test]
    fn buying_from_inside_closes_the_viewing() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        at_door(&c, &mut h, "loft_01");
        c.view(&mut h, "loft_01").unwrap();
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        assert!(c.state.viewing.is_none());
        assert_eq!(h.interior.as_deref(), Some("sample_loft_room"));
    }

    fn bungalow_zone_spot(c: &Controller) -> [f32; 3] {
        c.property("bungalow_03").unwrap().zones[0].centre
    }

    #[test]
    fn a_renter_is_warned_three_times_and_evicted_in_the_fourth_month() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.rent(&mut h, "bungalow_03").unwrap();
        h.vehicles = vec![
            Tracked {
                key: 11,
                pos: bungalow_zone_spot(&c),
            },
            Tracked {
                key: 12,
                pos: [9000.0, 9000.0, 0.0],
            },
        ];
        h.interior = Some("sample_bungalow_room".into());
        h.refuse_charge = true;
        for m in 6..=8 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert!(
            c.state.lease("bungalow_03").is_some(),
            "three months tolerated"
        );
        assert_eq!(
            h.notes
                .iter()
                .filter(|n| n.contains("Rent for Ocean View Bungalow missed"))
                .count(),
            3,
            "{:?}",
            h.notes
        );
        let money = h.money;
        h.date = GameDate::new(2026, 9, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.leases.is_empty());
        assert_eq!(h.money, money, "the deposit is kept");
        let entrance = c.property("bungalow_03").unwrap().entrance;
        assert_eq!((h.interior.as_deref(), h.position), (None, entrance));
        assert_eq!(h.moves, vec![(11, entrance, true)], "only the parked car");
        assert!(
            h.notes.iter().any(|n| n.contains("evicted")),
            "{:?}",
            h.notes
        );
        assert!(!h.notes.iter().any(|n| n.contains("left behind")));
    }

    #[test]
    fn a_car_that_cannot_be_moved_is_reported_where_it_stands() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.rent(&mut h, "bungalow_03").unwrap();
        let spot = bungalow_zone_spot(&c);
        h.vehicles = vec![Tracked { key: 5, pos: spot }];
        h.refuse_charge = true;
        h.refuse_move = true;
        h.date = GameDate::new(2026, 9, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.leases.is_empty());
        assert_eq!(h.vehicles[0].pos, spot, "the car stays where it was");
        assert!(
            h.notes
                .iter()
                .any(|n| n.contains("1 car") && n.contains("Ocean View Bungalow")),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn an_owner_is_paid_out_by_the_forced_sale() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(
            &mut h,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        )
        .unwrap();
        // the player can pay nothing; credits still arrive
        h.refuse_charge = true;
        for m in 6..=8 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        let expected = {
            let s = c.state.prepare_sell(&c.catalog, "loft_01").unwrap();
            (s.value, s.payoff)
        };
        let money = h.money;
        h.date = GameDate::new(2026, 9, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.owned.is_empty());
        let paid = h.money - money;
        assert!(paid > 0, "the owner is paid out");
        // the market and the condition move once more in the last month: close, not exact
        let rough = economy::eviction_payout(expected.0, expected.1);
        assert!(
            (paid - rough).abs() < rough / 10 + 1_000,
            "{paid} vs {rough}"
        );
        assert!(h.notes.iter().any(|n| n.contains("sold")), "{:?}", h.notes);
    }

    #[test]
    fn a_refused_payout_keeps_the_property_and_is_retried() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        h.refuse_charge = true;
        h.refuse_credit = true;
        for m in 6..=9 {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
        }
        assert!(c.state.in_forced_sale("loft_01"), "kept while unpaid");
        let money = h.money;
        c.tick(&mut h);
        c.tick(&mut h);
        let pending = |h: &FakeHost| {
            h.notes
                .iter()
                .filter(|n| n.contains("could not be paid"))
                .count()
        };
        assert_eq!(pending(&h), 1, "said once: {:?}", h.notes);
        assert_eq!(h.money, money);
        h.refuse_credit = false;
        c.tick(&mut h);
        assert!(
            c.state.owned.is_empty(),
            "sold once the payout went through"
        );
        let paid = h.money - money;
        assert!(paid > 0);
        assert!(h
            .notes
            .iter()
            .any(|n| n.contains("The bank sold Downtown Loft")));
        c.tick(&mut h);
        assert_eq!(h.money - money, paid, "paid once");
    }

    #[test]
    fn a_catch_up_pays_the_last_instalment_in_full_and_ends_the_loan() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.options.events = crate::core::options::EventSwitches::NONE;
        c.tick(&mut h);
        c.buy(
            &mut h,
            "loft_01",
            Payment::Financed {
                down: 70_000,
                months: 120,
            },
        )
        .unwrap();
        let loan = {
            let l = c
                .state
                .owned
                .iter_mut()
                .find(|o| o.id == "loft_01")
                .unwrap();
            let loan = l.loan.as_mut().unwrap();
            loan.months_left = 2;
            *loan
        };
        let mut expect = loan;
        let first = expect.due();
        expect.pay();
        let last = expect.due();
        assert_eq!(
            last,
            expect.left + expect.interest(),
            "the last one pays it off"
        );
        let running = c
            .state
            .quote(&c.catalog, &c.options, "loft_01", 0)
            .unwrap()
            .running
            .total();
        let money = h.money;
        h.date = GameDate::new(2026, 9, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.owned("loft_01").unwrap().loan.is_none(), "paid off");
        assert_eq!(money - h.money, first + last + 4 * running);
        assert!(
            h.notes
                .iter()
                .any(|n| n.contains("loan on Downtown Loft is paid off")),
            "{:?}",
            h.notes
        );
    }

    #[test]
    fn an_event_whose_cost_cannot_be_charged_neither_happens_nor_is_announced() {
        let ids = ["loft_01", "bungalow_03", "boat_05", "fixer_09"];
        let run = |refuse: bool| {
            let (mut c, mut h) = (controller(None), FakeHost::new());
            c.tick(&mut h);
            for id in ids {
                c.buy(&mut h, id, Payment::Cash).unwrap();
            }
            h.ctx = Context {
                disturbance: 5,
                ..Context::default()
            };
            h.refuse_charge = refuse;
            h.notes.clear();
            h.date = GameDate::new(2026, 8, 10).unwrap();
            c.tick(&mut h);
            let events = h
                .notes
                .iter()
                .filter(|n| {
                    n.contains("complained") || n.contains("Burglary") || n.contains("storm")
                })
                .count();
            let conditions: Vec<u32> = ids
                .iter()
                .map(|id| c.state.owned(id).unwrap().condition)
                .collect();
            (events, conditions, c)
        };
        let (charged, _, _) = run(false);
        assert!(charged > 0, "the check needs events that cost money");
        let (refused, conditions, c) = run(true);
        assert_eq!(refused, 0, "nothing announced");
        let start: Vec<u32> = ids
            .iter()
            .map(|id| c.property(id).unwrap().condition - 3 * 2)
            .collect();
        assert_eq!(conditions, start, "only three months of ageing");
    }

    #[test]
    fn a_crash_while_viewing_is_undone_after_load() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [1.0, 2.0, 3.0],
        });
        h.interior = Some("sample_villa_room".into());
        assert!(c.restore_after_load(&mut h));
        assert_eq!((h.position, h.interior.as_deref()), ([1.0, 2.0, 3.0], None));
        assert!(c.state.viewing.is_none());
        assert!(!c.restore_after_load(&mut h), "nothing left to undo");
        c.state.viewing = Some(Viewing {
            id: "gone_from_the_catalog".into(),
            door: [4.0, 5.0, 6.0],
        });
        assert!(c.restore_after_load(&mut h));
        assert_eq!(h.position, [4.0, 5.0, 6.0]);
        assert!(c.state.viewing.is_none());
    }

    #[test]
    fn a_stale_viewing_with_the_player_outside_is_just_cleared() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [1.0, 2.0, 3.0],
        });
        let at = h.position;
        assert!(c.restore_after_load(&mut h));
        assert_eq!(h.position, at, "not moved: the player is not inside");
        assert!(c.state.viewing.is_none());
    }

    #[test]
    fn a_refused_way_out_after_load_keeps_the_viewing_and_retries() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.state.viewing = Some(Viewing {
            id: "villa_07".into(),
            door: [1.0, 2.0, 3.0],
        });
        h.interior = Some("sample_villa_room".into());
        h.refuse_enter = true;
        assert!(!c.restore_after_load(&mut h));
        assert!(!c.restore_after_load(&mut h));
        assert!(c.state.viewing.is_some(), "kept for a later try");
        let said = h
            .notes
            .iter()
            .filter(|n| n.contains("not possible"))
            .count();
        assert_eq!(said, 1, "said once: {:?}", h.notes);
        h.refuse_enter = false;
        assert!(c.restore_after_load(&mut h));
        assert_eq!(h.position, [1.0, 2.0, 3.0]);
        assert!(c.state.viewing.is_none());
    }

    #[test]
    fn a_thirty_month_jump_evicts_once() {
        let (mut c, mut h) = (controller(None), FakeHost::new());
        c.tick(&mut h);
        c.rent(&mut h, "bungalow_03").unwrap();
        h.refuse_charge = true;
        h.date = GameDate::new(2028, 11, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.leases.is_empty());
        assert_eq!(
            h.notes
                .iter()
                .filter(|n| n.contains("You were evicted"))
                .count(),
            1,
            "{:?}",
            h.notes
        );
    }

    /// The whole first round in one go: view, rent, park, miss three months with a warning each,
    /// lose the lease in the fourth, the car comes to the door, the deposit is kept, and the
    /// state file holds exactly what is in memory.
    #[test]
    fn first_round_flow() {
        let dir = std::env::temp_dir().join(format!("estates-flow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let (mut c, mut h) = (controller(Some(path.clone())), FakeHost::new());
        c.tick(&mut h);
        let entrance = c.property("bungalow_03").unwrap().entrance;
        h.position = entrance;
        c.view(&mut h, "bungalow_03").unwrap();
        assert_eq!(h.interior.as_deref(), Some("sample_bungalow_room"));
        let money = h.money;
        c.rent(&mut h, "bungalow_03").unwrap();
        let lease = c.state.lease("bungalow_03").unwrap().clone();
        assert_eq!(money - h.money, lease.deposit);
        assert!(c.state.viewing.is_none());
        // the player drives a car into the outdoor zone and goes back in
        let zone = c.property("bungalow_03").unwrap().zones[0];
        assert_eq!(zone.kind, crate::core::catalog::ZoneKind::Outdoor);
        h.vehicles = vec![Tracked {
            key: 42,
            pos: [zone.centre[0] + 1.0, zone.centre[1], zone.centre[2]],
        }];
        h.position = [0.0; 3];
        // the money runs out
        h.refuse_charge = true;
        let money = h.money;
        for (i, m) in (6..=8).enumerate() {
            h.date = GameDate::new(2026, m, 10).unwrap();
            c.tick(&mut h);
            let warnings = h.notes.iter().filter(|n| n.contains("Rent for")).count();
            assert_eq!(warnings, i + 1, "one warning a month: {:?}", h.notes);
            assert!(c.state.lease("bungalow_03").is_some());
        }
        h.date = GameDate::new(2026, 9, 10).unwrap();
        c.tick(&mut h);
        assert!(c.state.leases.is_empty(), "evicted in the fourth month");
        assert_eq!(
            (h.interior.as_deref(), h.position),
            (None, entrance),
            "put out at the door"
        );
        assert_eq!(h.vehicles[0].pos, entrance, "the car came to the door");
        assert_eq!(h.money, money, "the deposit is kept, nothing credited");
        assert!(h.notes.iter().any(|n| n.contains("You were evicted")));
        // saved and read back identical
        let again = controller(Some(path.clone()));
        assert_eq!(again.state, c.state);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_state_file_is_written_and_read_back() {
        let dir = std::env::temp_dir().join(format!("estates-controller-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        {
            let (mut c, mut h) = (controller(Some(path.clone())), FakeHost::new());
            c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        }
        let again = controller(Some(path.clone()));
        assert!(again.state.owned("villa_07").is_some());
        // a damaged file is reported at start-up and moved aside
        std::fs::write(&path, "junk").unwrap();
        let _ = std::fs::remove_file(path.with_file_name("estates-state.txt.bak"));
        let mut broken = controller(Some(path.clone()));
        let mut h = FakeHost::new();
        broken.flush_startup_notices(&mut h);
        assert!(h.notes[0].contains("damaged"), "{:?}", h.notes);
        assert!(broken.state.owned.is_empty());
        // a newer file freezes the mod and is never overwritten
        let newer = persist::to_text(&again.state).replace(
            &format!("vce-state {}", crate::core::persist::VERSION),
            "vce-state 9",
        );
        std::fs::write(&path, &newer).unwrap();
        let mut frozen = controller(Some(path.clone()));
        assert!(frozen.is_frozen());
        frozen.buy(&mut h, "loft_01", Payment::Cash).unwrap();
        assert!(frozen.state.owned.is_empty(), "no purchase while frozen");
        frozen.tick(&mut h);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A game that moves the player over several frames: the controller waits for the end.
#[cfg(test)]
mod slow_moves {
    use super::tests::{controller, FakeHost, FakeMove};
    use super::*;
    use crate::core::state::Payment;

    const STREET: [f32; 3] = [600.0, 600.0, 0.0];

    fn slow() -> FakeHost {
        FakeHost {
            async_moves: true,
            ..FakeHost::new()
        }
    }

    fn at_villa(c: &Controller, h: &mut FakeHost) -> [f32; 3] {
        let e = c.property("villa_07").unwrap().entrance;
        h.position = [e[0] + 1.0, e[1], e[2]];
        h.position
    }

    #[test]
    fn a_viewing_waits_for_the_game_and_says_so_only_when_inside() {
        let (mut c, mut h) = (controller(None), slow());
        let door = at_villa(&c, &mut h);
        assert_eq!(c.view(&mut h, "villa_07"), Ok(()));
        assert!(c.moving() && h.interior.is_none());
        assert!(
            c.state.viewing.is_some(),
            "saved before the move, for a crash"
        );
        assert!(h.notes.is_empty(), "nothing said while moving");
        // other moves wait
        assert_eq!(c.view(&mut h, "villa_07"), Err(Refusal::Moving));
        assert!(!c.leave_view(&mut h));
        c.tick(&mut h);
        assert!(c.moving(), "still busy");
        h.finish_move(true);
        c.tick(&mut h);
        assert!(!c.moving());
        assert_eq!(h.interior.as_deref(), Some("sample_villa_room"));
        assert!(h.notes.last().unwrap().contains("Hillside Villa"));
        // leaving: the viewing stays until the game is done
        assert!(c.leave_view(&mut h));
        assert_eq!(h.queued, Some(FakeMove::Leave(door)));
        assert!(c.moving() && c.state.viewing.is_some());
        h.finish_move(true);
        c.tick(&mut h);
        assert!(!c.moving() && c.state.viewing.is_none());
        assert_eq!(h.position, door);
    }

    #[test]
    fn a_failed_entry_drops_the_viewing_unless_the_player_got_inside() {
        let (mut c, mut h) = (controller(None), slow());
        at_villa(&c, &mut h);
        c.view(&mut h, "villa_07").unwrap();
        h.finish_move(false);
        c.tick(&mut h);
        assert!(!c.moving() && c.state.viewing.is_none());
        assert!(h.notes.last().unwrap().contains("not possible right now"));
        // the game says failed but the player stands inside: the viewing stays, to leave by menu
        c.view(&mut h, "villa_07").unwrap();
        h.finish_move(false);
        h.interior = Some("sample_villa_room".into());
        c.tick(&mut h);
        assert!(c.state.viewing.is_some());
        // a failed exit keeps the viewing and says so
        assert!(c.leave_view(&mut h));
        h.finish_move(false);
        c.tick(&mut h);
        assert!(c.state.viewing.is_some() && !c.moving());
        assert!(h.notes.last().unwrap().contains("not possible right now"));
    }

    #[test]
    fn a_host_that_forgets_the_move_counts_as_failed() {
        let (mut c, mut h) = (controller(None), slow());
        at_villa(&c, &mut h);
        c.view(&mut h, "villa_07").unwrap();
        h.move_now = MoveState::Idle;
        c.tick(&mut h);
        assert!(!c.moving() && c.state.viewing.is_none());
    }

    #[test]
    fn a_failed_trip_refunds_the_fare_only_after_the_game_gave_up() {
        let mut c = controller(None);
        let text = catalog::SAMPLE.replace(
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\n",
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\ndoor -300.0 395.0 55.0\n",
        );
        c.catalog = catalog::parse(&text).0;
        c.options.fast_travel_cost = 500;
        let mut h = slow();
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = STREET;
        let money = h.money;
        assert_eq!(c.travel(&mut h, "villa_07"), Ok(()));
        assert_eq!(h.money, money - 500, "charged when the trip starts");
        assert_eq!(c.travel(&mut h, "villa_07"), Err(TravelRefusal::Moving));
        h.finish_move(false);
        c.tick(&mut h);
        assert_eq!((h.money, h.position), (money, STREET), "fare back");
        assert!(c.state.last_travel.is_none());
        // a good trip keeps the fare and starts the cooldown clock
        c.travel(&mut h, "villa_07").unwrap();
        h.finish_move(true);
        c.tick(&mut h);
        assert_eq!(h.money, money - 500);
        assert!(c.state.last_travel.is_some());
        assert!(h
            .notes
            .iter()
            .any(|n| n.contains("travelled to Hillside Villa")));
    }

    #[test]
    fn the_fare_of_a_running_trip_is_in_the_file_so_a_crash_cannot_lose_it() {
        let dir = std::env::temp_dir().join(format!("estates-trip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("estates-state.txt");
        let mut c = controller(Some(path.clone()));
        let text = catalog::SAMPLE.replace(
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\n",
            "bounds -320.0 400.0 50.0 -280.0 440.0 70.0\ndoor -300.0 395.0 55.0\n",
        );
        c.catalog = catalog::parse(&text).0;
        c.options.fast_travel_cost = 500;
        let mut h = slow();
        c.buy(&mut h, "villa_07", Payment::Cash).unwrap();
        h.position = STREET;
        let money = h.money;
        c.travel(&mut h, "villa_07").unwrap();
        // the game is still moving the player: the fare is owed back if this never ends
        assert_eq!(controller(Some(path.clone())).state.refund_pending, 500);
        c.tick(&mut h);
        assert_eq!(h.money, money - 500, "not paid back while the trip runs");
        h.finish_move(true);
        c.tick(&mut h);
        assert_eq!((h.money, c.state.refund_pending), (money - 500, 0));
        assert_eq!(controller(Some(path.clone())).state.refund_pending, 0);
        // a failed trip pays it back once and clears the file too
        c.state.last_travel = None;
        h.position = STREET;
        c.travel(&mut h, "villa_07").unwrap();
        h.finish_move(false);
        c.tick(&mut h);
        c.tick(&mut h);
        assert_eq!((h.money, c.state.refund_pending), (money - 500, 0));
        assert_eq!(controller(Some(path.clone())).state.refund_pending, 0);
        // a crash during the trip: the next start pays the fare back
        c.state.last_travel = None;
        c.travel(&mut h, "villa_07").unwrap();
        let mut after = controller(Some(path.clone()));
        after.catalog = c.catalog.clone();
        let mut fresh = FakeHost {
            money: h.money,
            position: STREET,
            ..FakeHost::new()
        };
        after.tick(&mut fresh);
        assert_eq!(
            fresh.money,
            money - 500,
            "the fare came back after the crash"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_interrupted_viewing_is_ended_by_a_slow_move_after_load() {
        let (mut c, mut h) = (controller(None), slow());
        c.state.viewing = Some(crate::core::state::Viewing {
            id: "villa_07".into(),
            door: STREET,
        });
        h.interior = Some("sample_villa_room".into());
        assert!(!c.restore_after_load(&mut h), "started, not resolved yet");
        assert!(c.moving());
        assert!(!c.restore_after_load(&mut h), "no second move meanwhile");
        h.finish_move(true);
        c.tick(&mut h);
        assert!(c.state.viewing.is_none() && h.position == STREET);
    }
}
