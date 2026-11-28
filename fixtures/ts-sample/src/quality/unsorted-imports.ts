import { logger } from "../util/log.js";
import { format } from "../completion/format.js";
import { Card, Card as _unused } from "../completion/format.js";

export function reportStatus() {
  logger.warn(format("status", { uppercase: true }), Card({ title: "Status" }));
}
