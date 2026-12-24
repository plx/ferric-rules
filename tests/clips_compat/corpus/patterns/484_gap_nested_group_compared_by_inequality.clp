; What comes before the nested group reads ?x only by `~?x`, or in a call. CLIPS then
; counts the results that the nested group has for any value: that for 1 frees 2 too.
(deffacts d (p 1) (p 2) (a 1) (a 2) (q 1) (b 1))
(defrule differs (p ?x) (not (and (a ~?x) (not (and (q ?x) (b ?))))) => (printout t "differs " ?x crlf))
(defrule tested (p ?x) (not (and (a ?) (test (> ?x 0)) (not (and (q ?x) (b ?))))) =>
  (printout t "tested " ?x crlf))
(defrule all (p ?x) (forall (a ~?x) (q ?x) (b ?)) => (printout t "all " ?x crlf))
(defrule some (p ?x) (not (and (a ~?x) (exists (q ?x) (b ?)))) => (printout t "some " ?x crlf))
(defrule equal (p ?x) (not (and (a ?x) (not (and (q ?x) (b ?))))) => (printout t "equal " ?x crlf))
(defrule any (p ?x) (not (and (a ?) (not (and (q ?x) (b ?))))) => (printout t "any " ?x crlf))
(defrule single (p ?x) (not (and (a ~?x) (not (q ?x)))) => (printout t "single " ?x crlf))
