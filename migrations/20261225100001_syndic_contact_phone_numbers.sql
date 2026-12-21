-- A Syndic contact's phone numbers, per community like the job title: the
-- office line may depend on the building. Null when there is none.
alter table memberships
    add column contact_phone_numbers text[];

alter table memberships
    add constraint memberships_contact_phone_numbers_syndic_only
        check (role = 'syndic' or contact_phone_numbers is null),
    add constraint memberships_contact_phone_numbers_count
        check (cardinality(contact_phone_numbers) between 1 and 5);
