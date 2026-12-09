---
title: Porting guide
description: "What Shopify's Ruby to Rust rewrite teaches about writing a port: exact output and Hyrum's law, errors, finding new cases, behavior beyond output, patterns that make the wrong port hard to write, and when to port a whole path."
---

# Porting guide

What to keep in mind while the Rust is being written. Moving traffic is in [Rollout](/docs/guides/rollout).

## How Shopify did it

<!-- include: docs/porting-guide.md#how-shopify-did-it -->

## Exact output, and Hyrum's law

<!-- include: docs/porting-guide.md#exact-output-and-hyrums-law -->

## Errors keep their cause

<!-- include: docs/porting-guide.md#errors-keep-their-cause -->

## Find the cases nobody wrote

<!-- include: docs/porting-guide.md#find-the-cases-nobody-wrote -->

## Behavior beyond output

<!-- include: docs/porting-guide.md#behavior-beyond-output -->

## Make the wrong port hard to write

<!-- include: docs/porting-guide.md#make-the-wrong-port-hard-to-write -->

## Port the whole path, not one more piece

<!-- include: docs/porting-guide.md#port-the-whole-path-not-one-more-piece -->
