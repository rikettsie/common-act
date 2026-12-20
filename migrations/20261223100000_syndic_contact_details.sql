-- A Syndic contact's job title (« Gestionnaire de copropriété ») and a
-- free description (« à contacter pour les travaux »), per community.
-- Named contact_* because memberships.role already exists.
alter table memberships
    add column contact_job_title   text,
    add column contact_description text;

alter table memberships
    add constraint memberships_contact_details_syndic_only
        check (role = 'syndic' or (contact_job_title is null and contact_description is null)),
    add constraint memberships_contact_job_title_length
        check (char_length(btrim(contact_job_title)) between 1 and 100),
    add constraint memberships_contact_description_length
        check (char_length(btrim(contact_description)) between 1 and 500);
