---
title: Rollout
description: "Move traffic from the original to the port with every step undoable, mirror before moving, and the check that stops each way a defect ships."
---

# Rollout

How to move real traffic from the original to the port so that every step can be undone, and which check stops each way a defect ships. Writing the port is in the [Porting guide](/docs/guides/porting).

Shopify moved its storefront from Ruby to Rust shop by shop, through routing rules on its edge proxy, and every rule could be withdrawn ([90 days to Black Friday](https://shopify.engineering/rust)). The practices below are theirs; the commands are where Rust Anything does the same for your app. Rust Anything does not route production traffic itself: percentage splits and canaries belong to your load balancer or proxy.

## Strangler fig at the router

<!-- include: docs/rollout.md#strangler-fig-at-the-router -->

## Every move is an undoable rule

<!-- include: docs/rollout.md#every-move-is-an-undoable-rule -->

## Pin each session to one side

<!-- include: docs/rollout.md#pin-each-session-to-one-side -->

## Exercise the kill switch before anything moves

<!-- include: docs/rollout.md#exercise-the-kill-switch-before-anything-moves -->

## Rehearse a failover on purpose

<!-- include: docs/rollout.md#rehearse-a-failover-on-purpose -->

## Mirror read-only traffic before moving it

<!-- include: docs/rollout.md#mirror-read-only-traffic-before-moving-it -->

## One system, not two modes

<!-- include: docs/rollout.md#one-system-not-two-modes -->

## Ways a defect ships, and what stops it

<!-- include: docs/rollout.md#ways-a-defect-ships-and-what-stops-it -->
