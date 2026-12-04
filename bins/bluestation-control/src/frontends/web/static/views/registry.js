// Node views by reported (or declared) node type. Each exports `sections(detail, ctx)`,
// returning the elements shown below the common node header.
import * as baseStation from './base_station.js';
import * as subscriberService from './subscriber_service.js';
import * as networkCore from './network_core.js';
import * as generic from './generic.js';

const byType = {
  BaseStation: baseStation,
  SubscriberService: subscriberService,
  NetworkCore: networkCore,
};

export function viewFor(nodeType) {
  return byType[nodeType] ?? generic;
}

// Sidebar groups, in display order.
export const GROUPS = [
  { type: 'BaseStation', title: 'Base stations' },
  { type: 'SubscriberService', title: 'Subscriber services' },
  { type: 'NetworkCore', title: 'Network cores' },
  { type: null, title: 'Other' },
];
