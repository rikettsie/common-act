-- Co-owners' phone numbers (0041), to reach them in an emergency: the
-- column the Syndic's contacts already use now takes owners' numbers too.
-- Only widens what is allowed, so the previous release still runs.
alter table memberships drop constraint memberships_contact_phone_numbers_syndic_only;
alter table memberships add constraint memberships_contact_phone_numbers_role
    check (role in ('syndic', 'owner') or contact_phone_numbers is null);

alter table community_events drop constraint community_events_kind;
alter table community_events add constraint community_events_kind check (kind in (
    'created', 'setting_changed', 'syndic_changed',
    'lot_added', 'lot_removed', 'tantiemes_changed', 'ownership_changed',
    'member_invited', 'member_joined', 'member_declined', 'member_removed',
    'co_member_added', 'co_member_removed',
    'cs_mandate_started', 'cs_mandate_ended',
    'phone_numbers_changed'
));
