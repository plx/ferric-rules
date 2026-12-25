; A late rule reads fields and addresses of old matches that no rule has read, also
; behind an old group.
(deftemplate t (slot a) (multislot m))
(deffunction tell (?rule $?values) (printout t ?rule " " ?values crlf))
(defrule start (declare (salience 10)) ?go <- (go 1) =>
  (retract ?go)
  (set-strategy breadth)
  (build "(defrule l1 ?f <- (r ?x ?y) (s ?z) (t (a ?x) (m $?all)) => (tell l1 (fact-slot-value ?f implied) ?x ?y ?z ?all))")
  (build "(defrule l2 (r ? ?y) (not (and (u ?) (v))) (s ?z) (w ?y) => (tell l2 ?y ?z))")
  (build "(defrule l3 ?f <- (r ? ?) (s ?) (x ?g&:(> (fact-index ?f) ?g)) => (tell l3 (fact-slot-value ?f implied) ?g))")
  (assert (w 5) (w 6) (x 2) (r 3 5) (s b) (go 2)))
(defrule remove (declare (salience 10)) ?go <- (go 2) ?r <- (r 1 ?) => (retract ?go ?r))
(defrule o1 (r ? ?) (s ?) => (tell o1))
(defrule o2 (r ?x ?) (not (and (u ?) (v))) (s ?z) => (tell o2 ?x ?z))
(deffacts d (t (a 1) (m p q)) (t (a 2) (m)) (r 1 5) (r 2 6) (s a) (go 1))
