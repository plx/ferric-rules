; A value is never the same as a multifield, not even one of the same value. Only
; a constraint that starts with the variable cannot be in a slot of one field, and
; there it can still be the first of several alternatives.
(deftemplate t (slot k) (slot s) (multislot m))
(deffacts start
  (t (k 1) (s a) (m a)) (t (k 2) (s b) (m)) (t (k 3) (s a) (m a b)) (go))
(defrule negated (t (k ?k) (m $?y)) (t (k ?k) (s ~$?y)) => (printout t "negated " ?k crlf))
(defrule after-test
  (t (k ?k) (m $?y)) (t (k ?k) (s :(> (length$ ?y) 0)&~$?y)) => (printout t "after-test " ?k crlf))
(defrule alternative
  (t (k ?k) (m $?y)) (t (k ?k) (s ~$?y|:(eq ?k 1))) => (printout t "alternative " ?k crlf))
(defrule never-first
  (t (k ?k) (m $?y)) (t (k ?k) (s $?y|:(eq ?k 1))) => (printout t "never-first " ?k crlf))
(defrule two (t (k ?k) (m $?y $?z)) (t (k ?k) (s ~$?y&~$?z)) => (printout t "two " ?k crlf))
(defrule in-not (t (k ?k) (m $?y)) (not (t (k ?k) (s ~$?y))) => (printout t "in-not " ?k crlf))
(defrule in-exists (t (k ?k) (m $?y)) (exists (t (s ~$?y))) => (printout t "in-exists " ?k crlf))
(defrule in-group
  (t (k ?k) (m $?y)) (not (and (go) (t (k ?k) (s ~$?y)))) => (printout t "in-group " ?k crlf))
(defrule in-forall (t (k 1) (m $?y)) (forall (t (k ?j)) (t (k ?j) (s ~$?y))) => (printout t "in-forall" crlf))
(defrule same-pattern (t (k ?k) (m $?y) (s ~$?y)) => (printout t "same-pattern " ?k crlf))
