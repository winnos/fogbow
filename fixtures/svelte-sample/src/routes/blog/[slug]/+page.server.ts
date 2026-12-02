import type { PageServerLoad } from './$types'

export const load: PageServerLoad = ({ params }) => ({ slug: params.slug })
