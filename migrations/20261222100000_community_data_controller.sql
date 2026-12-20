-- Who answers for the community's personal data (gdpr.md §1): named in the
-- invitation email and on the privacy notice. Set by the platform admin;
-- invitations are refused while it is missing.
alter table communities
    add column data_controller_name  text,
    add column data_controller_email citext;

alter table communities
    add constraint communities_data_controller_complete
        check ((data_controller_name is null) = (data_controller_email is null)),
    add constraint communities_data_controller_name_length
        check (char_length(btrim(data_controller_name)) between 1 and 120),
    add constraint communities_data_controller_email_format
        check (data_controller_email ~ '^[^@\s]+@[^@\s]+\.[^@\s]+$');
