// Subscriber service: its netcom connections (e.g. to this control service).
import { connectivityPanel } from '../components/connectivity.js';

export function sections(detail) {
  return [connectivityPanel(detail)];
}
