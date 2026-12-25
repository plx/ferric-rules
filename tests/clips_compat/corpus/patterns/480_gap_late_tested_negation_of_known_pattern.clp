; An older rule has the pattern of the leading `not`. CLIPS lets its first match block
; the late rule without running the test. `early` has another fact, but the same test.
(defrule start (declare (salience 10)) (go) =>
  (build "(defrule late (not (and (item ?x) (test (> ?x 1)))) => (printout t \"late\" crlf))"))
(defrule early (not (and (old ?x) (test (> ?x 1)))) (go) => (printout t "early" crlf))
(defrule old (item ?x) => (printout t "old " ?x crlf))
(deffacts d (go) (item 1) (old 1))
