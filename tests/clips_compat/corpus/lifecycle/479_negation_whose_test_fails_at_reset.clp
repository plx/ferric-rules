; A reset evaluates the test CE after a negation that starts a rule. If it is FALSE then,
; no fact blocks the rule or releases it before the next reset, although the test runs for
; each fact that matches and can have become TRUE. Without a condition of this kind in
; front, `plain` is blocked and released as usual.
(defglobal ?*level* = 0)
(deffunction above (?level ?name) (printout t "  test " ?name crlf) (> ?*level* ?level))
(defrule not-one
  (not (alarm ?)) (test (above 1 not)) => (printout t "not-one" crlf))
(defrule not-group
  (not (and (alarm ?x) (active ?x))) (test (above 1 group)) => (printout t "not-group" crlf))
(defrule for-all
  (forall (alarm ?x) (seen ?x)) (test (above 1 forall)) => (printout t "for-all" crlf))
(defrule not-tested
  (not (and (alarm ?x) (test (> ?*level* 0)))) (test (above 1 tested))
  => (printout t "not-tested" crlf))
(defrule plain
  (start) (not (alarm ?)) (test (above 1 plain)) => (printout t "plain" crlf))
(deffacts d (start))
