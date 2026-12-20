-- An owner known from the Syndic's list, not invited yet. On its own
-- migration: a new enum value cannot be used in the transaction adding it.
alter type membership_status add value 'listed' before 'invited';
