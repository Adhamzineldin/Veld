package server

import (
	"encoding/json"
	"fmt"
	"net/http"
)

// loadDemo runs the demo story through the API: organizations and members,
// publishes, a range deprecation, a yank and deployment records.
func (c *seedClient) loadDemo() error {
	owner, err := c.login(demoUsers[0].Email)
	if err != nil {
		return err
	}
	partnerTok, err := c.login(demoUsers[2].Email)
	if err != nil {
		return err
	}
	if err := c.loadOrgs(owner, partnerTok); err != nil {
		return err
	}
	platformPkgs, partnerPkgs := demoPublishes()
	for _, p := range platformPkgs {
		if err := c.publish(owner, p.org, p.name, p.version, p.extra); err != nil {
			return err
		}
	}
	for _, p := range partnerPkgs {
		if err := c.publish(partnerTok, p.org, p.name, p.version, p.extra); err != nil {
			return err
		}
	}
	return c.loadLifecycle(owner, partnerTok)
}

func (c *seedClient) loadOrgs(owner, partnerTok string) error {
	steps := []struct {
		what, path, token string
		body              any
	}{
		{"create organization demo-platform", "/api/v1/orgs", owner, map[string]string{"name": platform}},
		{"create organization demo-partner", "/api/v1/orgs", partnerTok, map[string]string{"name": partner}},
		{"invite demo-dev to demo-platform as admin", "/api/v1/orgs/" + platform + "/members", owner,
			map[string]string{"username": demoUsers[1].Username, "role": "admin"}},
	}
	for _, s := range steps {
		if err := c.step(s.what, http.MethodPost, s.path, s.token, s.body); err != nil {
			return err
		}
	}
	return c.acceptInvitations(demoUsers[1].Email)
}

// loadLifecycle deprecates the old library versions, yanks one service version
// and records where the services run.
func (c *seedClient) loadLifecycle(owner, partnerTok string) error {
	base := "/api/v1/packages/" + platform + "/"
	deploys := []struct{ pkg, version, env string }{
		{orders, "1.1.0", "staging"}, {orders, "1.1.0", "production"},
		{payments, "1.1.0", "staging"}, {payments, "1.1.0", "production"},
	}
	if err := c.step("deprecate common-types below 2.0.0", http.MethodPost, base+common+"/deprecate", owner,
		map[string]string{"range": "<2.0.0", "message": "Move to 2.x: 1.x gets no more fixes", "sunset": "2027-06-01T00:00:00Z"}); err != nil {
		return err
	}
	if err := c.step("yank payments-service 1.0.0", http.MethodPost, base+payments+"/1.0.0/yank", owner,
		map[string]string{"reason": "Refund rounding bug; use 1.1.0"}); err != nil {
		return err
	}
	for _, d := range deploys {
		if err := c.step("record "+d.pkg+" "+d.version+" in "+d.env, http.MethodPost, base+d.pkg+"/deployments", owner,
			map[string]string{"environment": d.env, "version": d.version}); err != nil {
			return err
		}
	}
	return c.step("record storefront-service 1.0.0 in staging", http.MethodPost,
		"/api/v1/packages/"+partner+"/"+storefr+"/deployments", partnerTok,
		map[string]string{"environment": "staging", "version": "1.0.0"})
}

// acceptInvitations lets the demo user accept every invitation addressed to
// it, so the demo members join through the same API a person would use.
func (c *seedClient) acceptInvitations(email string) error {
	token, err := c.login(email)
	if err != nil {
		return err
	}
	status, data, err := c.call(http.MethodGet, "/api/v1/invitations", token, nil)
	if err != nil || status != http.StatusOK {
		return fmt.Errorf("list invitations of %s: status %d: %v %s", email, status, err, data)
	}
	var open []struct {
		ID, Org string
	}
	if err := json.Unmarshal(data, &open); err != nil {
		return fmt.Errorf("list invitations of %s: %w", email, err)
	}
	for _, inv := range open {
		if err := c.step("accept the invitation to "+inv.Org, http.MethodPost,
			"/api/v1/invitations/"+inv.ID+"/accept", token, nil); err != nil {
			return err
		}
	}
	return nil
}
