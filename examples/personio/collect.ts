// Personio publishes every open position of a company as one XML feed.
export async function collect(ctx: Ctx, tenant: Tenant) {
  const res = await ctx.http({ url: `https://${tenant.slug}.jobs.personio.de/xml`, decode: "xml" }, { gone: [404] });
  const feed = res.xml?.["workzag-jobs"];
  if (feed === undefined) ctx.gone(`${tenant.slug} has no Personio feed`);
  for (const p of ctx.list(feed.position)) {
    const offices = [p.office, ...ctx.list(p.additionalOffices?.office)].filter((o) => typeof o === "string" && o.trim());
    const texts = ctx.list(p.jobDescriptions?.jobDescription).map((d) => d.value ?? "");
    ctx.emit("job", {
      external_id: String(p.id),
      url: `https://${tenant.slug}.jobs.personio.de/job/${p.id}`,
      title: p.name,
      company: p.subcompany || tenant.name,
      locations: offices,
      employment_type: p.employmentType,
      posted_at: ctx.date(p.createdAt),
      description: ctx.html(texts.join("</p><p>")),
    });
  }
}
