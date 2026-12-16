export async function collect(ctx: Ctx, tenant: Tenant) {
  const res = await ctx.http({ url: `https://boards-api.greenhouse.io/v1/boards/${tenant.slug}/jobs?content=true` }, { gone: [404, 410] });
  if (!Array.isArray(res.json?.jobs)) ctx.gone(`${tenant.slug} has no Greenhouse board`);
  for (const j of res.json.jobs) {
    ctx.emit("job", {
      external_id: String(j.id),
      url: j.absolute_url,
      title: j.title,
      company: tenant.name,
      locations: [j.location?.name].filter(Boolean),
      posted_at: ctx.date(j.first_published ?? j.updated_at),
      description: ctx.html(j.content),
    });
  }
}
