;; CLIPS activates `all` at the reset, as in 484_gap_leading_test_in_group, and Ferric when
;; (p) makes the `forall` true. The activation of `newer` is therefore the newer one in
;; CLIPS, and fires first.
(deffacts d (p))
(defrule all (forall (test (> 2 1)) (p)) => (printout t "all" crlf))
(defrule newer (p) => (printout t "newer" crlf))
