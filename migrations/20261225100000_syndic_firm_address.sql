-- The Syndic firm's head office address, shown under its name in the
-- settings. A business address, not personal data.
alter table communities
    add column syndic_address text;

alter table communities
    add constraint communities_syndic_address_length
        check (char_length(btrim(syndic_address)) between 1 and 300);
