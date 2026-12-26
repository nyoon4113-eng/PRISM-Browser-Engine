// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a person may choose about how files are fetched: the way they go,
//! what servers learn, and whom pages may not ask.

use url::Url;

/// How requests reach the web.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Route {
    #[default]
    Direct,
    /// Through an HTTP proxy, like `http://127.0.0.1:9000`. It is given the
    /// names of the servers, so nobody else is asked where those are.
    Through(String),
    /// Not at all, for this reason. While a private way is being opened,
    /// nothing may take the open one.
    Closed(String),
}

/// How a [`crate::Fetcher`] fetches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    pub route: Route,
    /// Say as little as can be: no engine's name, no labels in addresses
    /// that tell who came from where, and a wish not to be tracked.
    pub masked: bool,
    /// Pages may not ask companies that follow people from site to site.
    pub no_trackers: bool,
    /// Nor those that place advertisements.
    pub no_ads: bool,
    /// Ask over an encrypted connection first, where an address does not.
    pub secure_first: bool,
}

const TRACKERS: &[&str] = &[
    "2o7.net",
    "adobedtm.com",
    "amplitude.com",
    "app-measurement.com",
    "appsflyer.com",
    "branch.io",
    "bluekai.com",
    "braze.com",
    "bugsnag.com",
    "chartbeat.com",
    "chartbeat.net",
    "clarity.ms",
    "cloudflareinsights.com",
    "comscore.com",
    "connect.facebook.net",
    "crazyegg.com",
    "crwdcntrl.net",
    "demdex.net",
    "everesttech.net",
    "exelator.com",
    "facebook.net",
    "fullstory.com",
    "google-analytics.com",
    "googletagmanager.com",
    "heapanalytics.com",
    "hotjar.com",
    "hotjar.io",
    "imrworldwide.com",
    "kissmetrics.com",
    "krxd.net",
    "logrocket.com",
    "matomo.cloud",
    "mixpanel.com",
    "mouseflow.com",
    "mxpnl.com",
    "newrelic.com",
    "nr-data.net",
    "omtrdc.net",
    "onetrust.io",
    "optimizely.com",
    "parsely.com",
    "permutive.com",
    "quantcount.com",
    "quantserve.com",
    "rlcdn.com",
    "scorecardresearch.com",
    "segment.com",
    "segment.io",
    "sentry.io",
    "snowplowanalytics.com",
    "statcounter.com",
    "tealiumiq.com",
    "tiqcdn.com",
    "urchin.com",
];

const ADS: &[&str] = &[
    "33across.com",
    "ad.gt",
    "adform.net",
    "adnxs.com",
    "adroll.com",
    "ads-twitter.com",
    "adsafeprotected.com",
    "adsrvr.org",
    "adtechus.com",
    "advertising.com",
    "amazon-adsystem.com",
    "bidswitch.net",
    "casalemedia.com",
    "contextweb.com",
    "criteo.com",
    "criteo.net",
    "doubleclick.net",
    "doubleverify.com",
    "googleadservices.com",
    "googlesyndication.com",
    "indexww.com",
    "innovid.com",
    "lijit.com",
    "liveintent.com",
    "media.net",
    "moatads.com",
    "openx.net",
    "outbrain.com",
    "pubmatic.com",
    "rubiconproject.com",
    "sharethrough.com",
    "smartadserver.com",
    "sonobi.com",
    "spotxchange.com",
    "taboola.com",
    "teads.tv",
    "triplelift.com",
    "tribalfusion.com",
    "yieldmo.com",
    "zedo.com",
];

/// Labels in addresses that only tell who sent a person where.
const LABELS: &[&str] = &[
    "dclid",
    "fbclid",
    "gbraid",
    "gclid",
    "igshid",
    "mc_cid",
    "mc_eid",
    "mkt_tok",
    "msclkid",
    "oly_anon_id",
    "oly_enc_id",
    "twclid",
    "ttclid",
    "vero_id",
    "wbraid",
    "yclid",
    "_hsenc",
    "_hsmi",
];

fn on(list: &[&str], url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    list.iter().any(|name| {
        let rest = host.strip_suffix(name);
        rest.is_some_and(|r| r.is_empty() || r.ends_with('.'))
    })
}

impl Rules {
    /// Whether a page may not have the file at `url`.
    pub(crate) fn bars(&self, url: &Url) -> bool {
        self.no_trackers && on(TRACKERS, url) || self.no_ads && on(ADS, url)
    }

    /// The address to ask for.
    pub(crate) fn clean(&self, url: &Url) -> Url {
        let mut url = url.clone();
        let label = |k: &str| k.starts_with("utm_") || LABELS.contains(&k);
        if self.masked && url.query_pairs().any(|(k, _)| label(&k)) {
            let query = url.query().unwrap_or("").to_owned();
            // Taken out as written, so the rest reads the same to its server.
            let kept: Vec<&str> = (query.split('&'))
                .filter(|p| !label(p.split('=').next().unwrap_or("")))
                .collect();
            url.set_query((!kept.is_empty()).then(|| kept.join("&")).as_deref());
        }
        url
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).expect("reads")
    }

    #[test]
    fn trackers_and_ads_are_known_by_their_names() {
        let both = Rules {
            no_trackers: true,
            no_ads: true,
            ..Rules::default()
        };
        assert!(both.bars(&url("https://www.google-analytics.com/a.js")));
        assert!(both.bars(&url("https://securepubads.g.doubleclick.net/x")));
        // Only whole names count.
        assert!(!both.bars(&url("https://notdoubleclick.net/")));
        assert!(!both.bars(&url("https://a.org/doubleclick.net")));
        assert!(!Rules::default().bars(&url("https://doubleclick.net/")));
    }

    #[test]
    fn a_mask_takes_the_labels_off_addresses() {
        let masked = Rules {
            masked: true,
            ..Rules::default()
        };
        let clean = |u| masked.clean(&url(u)).to_string();
        assert_eq!(
            clean("https://a.org/x?b=1%202&utm_source=n&fbclid=9&c=#d"),
            "https://a.org/x?b=1%202&c=#d"
        );
        assert_eq!(clean("https://a.org/?gclid=1"), "https://a.org/");
        assert_eq!(clean("https://a.org/?a&b"), "https://a.org/?a&b");
        let plain = "https://a.org/?gclid=1";
        assert_eq!(Rules::default().clean(&url(plain)).as_str(), plain);
    }
}
