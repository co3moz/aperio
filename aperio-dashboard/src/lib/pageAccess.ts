/**
 * Whether the page on screen has to be left for the overview.
 *
 * `page` is the open page's entry in the list this session's role may see,
 * `undefined` when it is not in that list. A page that belongs to a module is
 * left only once the server has said which modules run: the session usually
 * answers first, and treating "not known yet" as "not running" sent every
 * reload and shared link of a module's page to the overview.
 */
export function mustLeavePage(
  page: { module?: string } | undefined,
  modulesKnown: boolean,
  isActive: (moduleId: string) => boolean,
): boolean {
  if (!page) return true
  return modulesKnown && page.module !== undefined && !isActive(page.module)
}
