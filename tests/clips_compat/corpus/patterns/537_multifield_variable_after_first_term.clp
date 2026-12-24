; The first term decides how many fields a constraint takes. One that starts with
; a test takes one, which equals a multifield of one value if no other constraint
; of the slot takes a multifield.
(deftemplate t (slot k) (multislot m))
(deffacts start (y) (y a) (y b) (y a b) (t (k 0) (m)) (t (k 1) (m a)) (t (k 2) (m a b)) (o a) (o b) (o a b))
(defrule one (y $?y) (o :(eq 1 1)&$?y) => (printout t "one " ?y crlf))
(defrule one-negated (y $?y) (o :(eq 1 1)&~$?y) => (printout t "one-negated " ?y crlf))
(defrule slot (y $?y) (t (k ?k) (m :(eq 1 1)&$?y)) => (printout t "slot " ?y " " ?k crlf))
(defrule slot-alternative
  (y $?y) (t (k ?k) (m :(eq 1 2)|$?y b)) => (printout t "slot-alternative " ?y " " ?k crlf))
(defrule slot-second (y $?y) (t (k ?k) (m ? :(eq 1 1)&~$?y)) => (printout t "slot-second " ?y " " ?k crlf))
(defrule beside-multifield
  (y $?y) (t (k ?k) (m $?z :(eq 1 1)&~$?y)) => (printout t "beside " ?y ?z " " ?k crlf))
(defrule beside-multifield-equal
  (y $?y) (t (k ?k) (m $?z :(eq 1 1)&$?y)) => (printout t "never " ?y ?z " " ?k crlf))
(defrule in-not (y $?y) (not (t (m :(eq 1 1)&$?y))) => (printout t "in-not " ?y crlf))
(defrule in-exists (y $?y) (exists (o :(eq 1 1)&$?y)) => (printout t "in-exists " ?y crlf))
