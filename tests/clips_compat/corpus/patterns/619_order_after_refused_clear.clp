;; A clear in a rule is refused, but removes all facts. A new fact then blocks and releases
;; the rules in the order of their patterns, as after a reset.
(defrule wipe (p) => (clear))
(defrule one (go) (not (b ?x)) => (printout t "one "))
(defrule two (go) (not (b 1)) => (printout t "two "))
(defrule three (go) (not (b ~2)) => (printout t "three "))
