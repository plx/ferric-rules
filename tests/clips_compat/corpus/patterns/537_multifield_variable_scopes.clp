; A single-valued slot may have to equal a variable that a multislot binds only in
; another branch of an or, or inside a not, an exists or a forall.
(deftemplate t (slot s) (multislot m))
(deffacts start (o a) (t (s a) (m a)))
(defrule either (o $?y) (or (t (m $?y)) (t (s :(eq 1 1)&$?y))) => (printout t "either " ?y crlf))
(defrule either-group
  (o $?y) (or (t (m $?y)) (and (o $?y) (not (t (s :(eq 1 1)&$?y))))) => (printout t "either-group " ?y crlf))
(defrule either-variable
  (o $?y) (o $?z) (or (t (m $?y)) (t (m b $?z))) (not (t (s :(eq 1 1)&$?y|:(eq 1 1)&$?z)))
  =>
  (printout t "either-variable " ?y ?z crlf))
(defrule after-not
  (o $?y) (not (t (m b $?y))) (not (t (s :(eq 1 1)&$?y))) => (printout t "after-not " ?y crlf))
(defrule before
  (not (t (m $?y b))) (o $?y) (not (t (s :(eq 1 1)&$?y))) => (printout t "before " ?y crlf))
(defrule after-group
  (o $?y) (not (and (t (m $?y)) (o b))) (not (t (s :(eq 1 1)&$?y))) => (printout t "after-group " ?y crlf))
(defrule after-exists
  (o $?y) (exists (t (m $?y))) (not (t (s :(eq 1 1)&$?y))) => (printout t "after-exists " ?y crlf))
(defrule after-forall
  (o $?y) (forall (o $?y) (t (m $?y))) (not (t (s :(eq 1 1)&$?y))) => (printout t "after-forall " ?y crlf))
