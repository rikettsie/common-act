-- An owner who declined may ask to come back (0042): their request is
-- recorded in the community's history. Only adds a kind, so the previous
-- release still runs.
alter table community_events drop constraint community_events_kind;
alter table community_events add constraint community_events_kind check (kind in (
    'created', 'setting_changed', 'syndic_changed',
    'lot_added', 'lot_removed', 'tantiemes_changed', 'ownership_changed',
    'member_invited', 'member_joined', 'member_declined', 'member_removed',
    'member_return_requested',
    'co_member_added', 'co_member_removed',
    'cs_mandate_started', 'cs_mandate_ended',
    'phone_numbers_changed'
));
