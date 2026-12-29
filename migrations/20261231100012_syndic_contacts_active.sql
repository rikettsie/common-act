-- Syndic contacts added in the settings stayed `listed`, waiting for the
-- handoff (0032) and access (0033) tickets, which expect them `active` but
-- never activated them: the handoff said to add a contact although there
-- was one. Contacts are now active once added; those already listed are
-- activated. Nothing is sent: the Syndic is emailed only when the CS hands
-- or shows a subject to them.
update memberships
set status = 'active', joined_at = coalesce(joined_at, now())
where role = 'syndic' and status = 'listed';
