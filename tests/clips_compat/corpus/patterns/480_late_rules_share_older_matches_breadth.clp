; A late rule sees the matches that it finds in the opposite order of the newest
; older rule, and new ones before them. Each one here copies an order that several
; rules before it have turned round, also if those rules or some matches have gone.
(defrule start (declare (salience 10)) => (set-strategy breadth))
(defrule first (item ?x) (go 0) => (printout t "first " ?x crlf))
(deffacts d (item 1) (item 2))
