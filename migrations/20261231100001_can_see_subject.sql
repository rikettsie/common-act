-- Who may see a subject, written once (plan 0044) instead of in every
-- query: a member sees a subject once it is open, unless it is private;
-- the author and the CS always see it; a participant sees a private one
-- once open.
create function can_see_subject(p_subject uuid, p_member uuid, p_is_cs boolean)
returns boolean
language sql stable
as $$
    select exists (
        select 1 from subjects s
        where s.id = p_subject
          and (s.opened_at is not null or s.author_membership_id = p_member or p_is_cs)
          and (s.visibility = 'public' or s.author_membership_id = p_member or p_is_cs
               or exists (select 1 from subject_participants sp
                          where sp.subject_id = s.id and sp.membership_id = p_member))
    )
$$;
