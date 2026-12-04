// Nodes of a type without a dedicated view: what every node reports.
import { connectivityPanel } from '../components/connectivity.js';

export function sections(detail) {
  return [connectivityPanel(detail)];
}
