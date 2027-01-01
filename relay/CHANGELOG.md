# Changelog

## 0.1.0 (2027-01-01)


### Features

* **mobile:** rebuild the phone app, with host methods and a TestFlight pipeline ([8b1da33](https://github.com/utensils/claudette/commit/8b1da3374996b7e14540f2bb7d84450c4b1ad449))
* **relay:** ask before showing a team this device doesn't recognize ([#1567](https://github.com/utensils/claudette/issues/1567)) ([9383101](https://github.com/utensils/claudette/commit/9383101ec55248307e23ff70fe1c2e82104bdb89))
* **relay:** optional self-hostable relay for devices, people and documents ([6572df9](https://github.com/utensils/claudette/commit/6572df990ca8004bf8cf1ac0874e673b8fcfda04))


### Bug Fixes

* **relay:** check what files from other devices really are ([#1533](https://github.com/utensils/claudette/issues/1533)) ([a63b66d](https://github.com/utensils/claudette/commit/a63b66d25c4cfd26d3f4ff0971ca86ceaf4a5342))
* **relay:** close the last gaps in who counts as the owner ([#1566](https://github.com/utensils/claudette/issues/1566)) ([0d29657](https://github.com/utensils/claudette/commit/0d2965701907237a7ca191136f2af869244fba94))
* **relay:** filter workspace events and re-check queued messages ([#1536](https://github.com/utensils/claudette/issues/1536)) ([375a6f8](https://github.com/utensils/claudette/commit/375a6f8edaa39d907f265655d3ce7c0a73cca7a5))
* **relay:** fix team quarantine and leave gaps left after [#1471](https://github.com/utensils/claudette/issues/1471) ([#1541](https://github.com/utensils/claudette/issues/1541)) ([38f491c](https://github.com/utensils/claudette/commit/38f491ca9f41ff094ca4aaecee47ae2cfbfc17c4))
* **relay:** keep a good team and its items while another invite fails ([#1550](https://github.com/utensils/claudette/issues/1550)) ([83487ba](https://github.com/utensils/claudette/commit/83487ba5c58ea7742c8b175fcf1246e94b5486b0))
* **relay:** keep who wrote each message in a fork ([#1530](https://github.com/utensils/claudette/issues/1530)) ([0b85d86](https://github.com/utensils/claudette/commit/0b85d86b62403c05a08dec29d4823962bfc941ea))
* **relay:** let only an approver answer with a permission that lasts ([#1545](https://github.com/utensils/claudette/issues/1545)) ([725f72d](https://github.com/utensils/claudette/commit/725f72dece0eb55c17d85a19e36020acef47962a))
* **relay:** never give a lasting approval nobody chose ([#1531](https://github.com/utensils/claudette/issues/1531)) ([f3a8f07](https://github.com/utensils/claudette/commit/f3a8f07cdf65d9dcfb4d90ef17c8bec376b2bdc5))
* **relay:** recover from a failed own-log check and notice missed revocations ([#1564](https://github.com/utensils/claudette/issues/1564)) ([b227809](https://github.com/utensils/claudette/commit/b227809954792d85a6c5cb77d28d3321f6991708)), closes [#1488](https://github.com/utensils/claudette/issues/1488)
* **relay:** settle sign-out, removal, team and factory edge cases ([77304a1](https://github.com/utensils/claudette/commit/77304a1aee4a273e2a0dfeb6a96301197af4950d))
* **relay:** stop a removed person's work after their session or a restart ([#1532](https://github.com/utensils/claudette/issues/1532)) ([00802cd](https://github.com/utensils/claudette/commit/00802cd028e895b7611bac48399205550d50b30e))
