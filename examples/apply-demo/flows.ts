export async function signed_in(ctx: Ctx) {
  await ctx.goto("/account");
  await ctx.assert({ css: ["a[href*='logout']", "text=Sign out"] });
}

export async function apply(ctx: Ctx, input: { job_url: string; cover_text: string; cv_path: string }) {
  await signed_in(ctx);
  await ctx.goto(input.job_url);
  if (await ctx.visible("dialog.cookies")) await ctx.click("dialog.cookies button.accept");
  await ctx.click(["button.apply", "text=Apply"]);
  await ctx.fill("textarea[name=message]", input.cover_text);
  if (await ctx.visible("input[type=file]")) await ctx.upload("input[type=file]", input.cv_path);
  const ok = await ctx.approve({ cover_text: input.cover_text, cv_path: input.cv_path }, { screenshot: true });
  await ctx.final(ok, () => ctx.click(["button[type=submit]", "text=Send application"]));
  await ctx.assert({ text: ["Thank you", "Application sent"], timeout: "30s" });
}
